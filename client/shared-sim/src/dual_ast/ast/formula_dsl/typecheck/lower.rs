//! Declaration collection, `let` cycle-checked resolution, and item/Impulse lowering (s-911).
//!
//! Guarantees:
//! - Rejects duplicate/undefined symbols, forbidden write targets, and pure Dataflow cycles
//!   fail-closed while permitting `SetVar -> StateVar` Impulse feedback edges.
//! - Enforces [`MAX_LOGIC_NODES_PER_TICK`] on every node insertion.
//!
//! Non-guarantees:
//! - Expression typechecking (see [`super::expr`]) or canonical ordering (see [`super::canonical`]).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use super::super::super::formula_graph::FormulaGraph;
use super::super::super::formula_types::{
    FormulaFieldChannel, FormulaOp, FormulaValue, FormulaValueType,
};
use super::super::super::nodes::MAX_LOGIC_NODES_PER_TICK;
use super::super::error::{
    FormulaDslError, FormulaDslErrorKind, FormulaDslSpan, MAX_FORMULA_DSL_EXPR_DEPTH,
};
use super::super::fields::{
    infer_read_field_type, is_forbidden_write_field, resolve_field_id, validate_write_type,
};
use super::super::syntax::{
    ParsedBindTarget, ParsedCompRef, ParsedEntityRef, ParsedItem, ParsedProgram,
};
use super::expr::{eval_const_expr, type_mismatch};
use crate::scene_store::{ComponentId, EntityId};

/// Typecheck and lower a [`ParsedProgram`] into a canonical [`FormulaGraph`].
pub(in super::super) fn lower_program(
    program: &ParsedProgram,
) -> Result<FormulaGraph, FormulaDslError> {
    let mut ctx = LowerCtx::default();
    ctx.collect_declarations(program)?;
    ctx.lower_all(program)?;
    ctx.finalize_canonical_graph()
}

#[derive(Clone, Debug)]
pub(super) enum SymbolEntry {
    BindComp {
        component_id: ComponentId,
    },
    BindEntity {
        entity_id: EntityId,
    },
    BindCompField {
        node_idx: usize,
        component_id: ComponentId,
        field_id: u32,
        value_type: FormulaValueType,
    },
    StateVar {
        node_idx: usize,
        value_type: FormulaValueType,
    },
    LetPending {
        item_idx: usize,
        declared_ty: Option<FormulaValueType>,
    },
    LetResolved {
        node_idx: usize,
        value_type: FormulaValueType,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VisitState {
    Visiting,
    Visited,
}

#[derive(Clone, Debug)]
pub(super) struct DraftNode {
    /// Optional explicit user name (`bind` / `var` / `let`); `None` becomes `n_<canonical_id>`.
    pub(super) name: Option<String>,
    pub(super) op: FormulaOp,
    pub(super) value_type: FormulaValueType,
    pub(super) in_a_node: Option<usize>,
    pub(super) in_b_node: Option<usize>,
    pub(super) in_c_node: Option<usize>,
    pub(super) in_a_ext_comp: ComponentId,
    pub(super) impulse_in_node: Option<usize>,
    pub(super) impulse_in_slot: u8,
    pub(super) source_entity: EntityId,
    pub(super) source_field_id: u32,
    pub(super) target_entity: EntityId,
    pub(super) target_var_node: Option<usize>,
    pub(super) target_ext_comp: ComponentId,
    pub(super) target_field_id: u32,
    pub(super) field_channel: FormulaFieldChannel,
    pub(super) const_value: FormulaValue,
}

impl DraftNode {
    pub(super) fn blank(op: FormulaOp, value_type: FormulaValueType) -> Self {
        Self {
            name: None,
            op,
            value_type,
            in_a_node: None,
            in_b_node: None,
            in_c_node: None,
            in_a_ext_comp: 0,
            impulse_in_node: None,
            impulse_in_slot: 0,
            source_entity: 0,
            source_field_id: 0,
            target_entity: 0,
            target_var_node: None,
            target_ext_comp: 0,
            target_field_id: 0,
            field_channel: FormulaFieldChannel::Whole,
            const_value: FormulaValue::default(),
        }
    }
}

#[derive(Default)]
pub(super) struct LowerCtx {
    pub(super) symbols: BTreeMap<String, SymbolEntry>,
    pub(super) nodes: Vec<DraftNode>,
    let_visit: BTreeMap<String, VisitState>,
    let_stack: Vec<String>,
    pub(super) eval_depth: usize,
}

impl LowerCtx {
    pub(super) fn enter_eval_depth(&mut self, span: FormulaDslSpan) -> Result<(), FormulaDslError> {
        self.eval_depth += 1;
        if self.eval_depth > MAX_FORMULA_DSL_EXPR_DEPTH {
            self.eval_depth -= 1;
            return Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::ExprDepthExceeded {
                    max: MAX_FORMULA_DSL_EXPR_DEPTH,
                },
            ));
        }
        Ok(())
    }
    pub(super) fn push_node(
        &mut self,
        node: DraftNode,
        span: FormulaDslSpan,
    ) -> Result<usize, FormulaDslError> {
        if self.nodes.len() >= MAX_LOGIC_NODES_PER_TICK {
            return Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::TooManyNodes {
                    count: self.nodes.len() + 1,
                    max: MAX_LOGIC_NODES_PER_TICK,
                },
            ));
        }
        let idx = self.nodes.len();
        self.nodes.push(node);
        Ok(idx)
    }

    fn collect_declarations(&mut self, program: &ParsedProgram) -> Result<(), FormulaDslError> {
        for (item_idx, item) in program.items.iter().enumerate() {
            match item {
                ParsedItem::Bind {
                    span,
                    name,
                    ty,
                    target,
                } => {
                    self.ensure_unique(name, *span)?;
                    match target {
                        ParsedBindTarget::Comp(cid) => {
                            if let Some(t) = ty {
                                if *t != FormulaValueType::ComponentRef {
                                    return Err(type_mismatch(*span, "ComponentRef", t.as_str()));
                                }
                            }
                            self.symbols
                                .insert(name.clone(), SymbolEntry::BindComp { component_id: *cid });
                        }
                        ParsedBindTarget::Entity(eid) => {
                            if let Some(t) = ty {
                                if *t != FormulaValueType::EntityRef {
                                    return Err(type_mismatch(*span, "EntityRef", t.as_str()));
                                }
                            }
                            self.symbols
                                .insert(name.clone(), SymbolEntry::BindEntity { entity_id: *eid });
                        }
                        ParsedBindTarget::CompField {
                            component_id,
                            field,
                            channel,
                        } => {
                            let field_id = resolve_field_id(field)?;
                            let inferred =
                                infer_read_field_type(field_id, *channel).ok_or_else(|| {
                                    FormulaDslError::new(
                                        *span,
                                        FormulaDslErrorKind::InvalidChannel {
                                            field_id,
                                            channel: *channel,
                                        },
                                    )
                                })?;
                            if let Some(t) = ty {
                                if *t != inferred {
                                    return Err(type_mismatch(
                                        *span,
                                        inferred.as_str(),
                                        t.as_str(),
                                    ));
                                }
                            }
                            let mut node =
                                DraftNode::blank(FormulaOp::ReadComponentField, inferred);
                            node.name = Some(name.clone());
                            node.in_a_ext_comp = *component_id;
                            node.source_field_id = field_id;
                            node.field_channel = *channel;
                            let node_idx = self.push_node(node, *span)?;
                            self.symbols.insert(
                                name.clone(),
                                SymbolEntry::BindCompField {
                                    node_idx,
                                    component_id: *component_id,
                                    field_id,
                                    value_type: inferred,
                                },
                            );
                        }
                    }
                }
                ParsedItem::Var {
                    span,
                    name,
                    ty,
                    init,
                } => {
                    self.ensure_unique(name, *span)?;
                    let const_val = eval_const_expr(init, *ty)?;
                    let mut node = DraftNode::blank(FormulaOp::StateVar, *ty);
                    node.name = Some(name.clone());
                    node.const_value = const_val;
                    match const_val {
                        FormulaValue::EntityRef(eid) => node.source_entity = eid,
                        FormulaValue::ComponentRef(cid) => node.target_ext_comp = cid,
                        _ => {}
                    }
                    let node_idx = self.push_node(node, *span)?;
                    self.symbols.insert(
                        name.clone(),
                        SymbolEntry::StateVar {
                            node_idx,
                            value_type: *ty,
                        },
                    );
                }
                ParsedItem::Let { span, name, ty, .. } => {
                    self.ensure_unique(name, *span)?;
                    self.symbols.insert(
                        name.clone(),
                        SymbolEntry::LetPending {
                            item_idx,
                            declared_ty: *ty,
                        },
                    );
                }
                ParsedItem::DriveField { .. }
                | ParsedItem::DriveTransformDelta { .. }
                | ParsedItem::Display { .. }
                | ParsedItem::OnBlock { .. } => {}
            }
        }
        Ok(())
    }

    fn ensure_unique(&self, name: &str, span: FormulaDslSpan) -> Result<(), FormulaDslError> {
        if self.symbols.contains_key(name) {
            return Err(FormulaDslError::new(
                span,
                FormulaDslErrorKind::DuplicateSymbol {
                    name: name.to_owned(),
                },
            ));
        }
        Ok(())
    }

    fn lower_all(&mut self, program: &ParsedProgram) -> Result<(), FormulaDslError> {
        for item in &program.items {
            if let ParsedItem::Let { name, span, .. } = item {
                self.resolve_let(name, *span, program)?;
            }
        }
        for item in &program.items {
            match item {
                ParsedItem::DriveField {
                    span,
                    target,
                    field,
                    channel,
                    expr,
                } => {
                    let target_cid = self.resolve_comp_ref(target)?;
                    let field_id = resolve_field_id(field)?;
                    if is_forbidden_write_field(field_id) {
                        return Err(FormulaDslError::new(
                            *span,
                            FormulaDslErrorKind::ForbiddenTargetField { field_id },
                        ));
                    }
                    let (val_idx, val_ty) = self.lower_expr(expr, program)?;
                    validate_write_type(*span, field_id, *channel, val_ty)?;
                    let mut node = DraftNode::blank(FormulaOp::DriveField, val_ty);
                    node.in_a_node = Some(val_idx);
                    node.target_ext_comp = target_cid;
                    node.target_field_id = field_id;
                    node.field_channel = *channel;
                    self.push_node(node, *span)?;
                }
                ParsedItem::DriveTransformDelta {
                    span,
                    target,
                    delta_pos_y,
                    delta_yaw,
                } => {
                    let target_eid = self.resolve_entity_ref(target)?;
                    let in_a_node = match delta_pos_y {
                        Some(e) => {
                            let (idx, ty) = self.lower_expr(e, program)?;
                            if !matches!(ty, FormulaValueType::F32 | FormulaValueType::Vec3) {
                                return Err(type_mismatch(e.span, "F32 or Vec3", ty.as_str()));
                            }
                            Some(idx)
                        }
                        None => None,
                    };
                    let in_b_node = match delta_yaw {
                        Some(e) => {
                            let (idx, ty) = self.lower_expr(e, program)?;
                            if ty != FormulaValueType::F32 {
                                return Err(type_mismatch(e.span, "F32", ty.as_str()));
                            }
                            Some(idx)
                        }
                        None => None,
                    };
                    let mut node =
                        DraftNode::blank(FormulaOp::DriveTransformDelta, FormulaValueType::F32);
                    node.target_entity = target_eid;
                    node.in_a_node = in_a_node;
                    node.in_b_node = in_b_node;
                    self.push_node(node, *span)?;
                }
                ParsedItem::Display { span, expr } => {
                    let (val_idx, val_ty) = self.lower_expr(expr, program)?;
                    let mut node = DraftNode::blank(FormulaOp::Display, val_ty);
                    node.in_a_node = Some(val_idx);
                    self.push_node(node, *span)?;
                }
                ParsedItem::OnBlock {
                    span,
                    trigger,
                    stmts,
                } => {
                    let trig_idx = self.lower_trigger(*span, trigger, program)?;
                    self.lower_impulse_chain(trig_idx, 0, stmts, program)?;
                }
                ParsedItem::Bind { .. } | ParsedItem::Var { .. } | ParsedItem::Let { .. } => {}
            }
        }
        Ok(())
    }

    pub(super) fn resolve_let(
        &mut self,
        name: &str,
        use_span: FormulaDslSpan,
        program: &ParsedProgram,
    ) -> Result<(usize, FormulaValueType), FormulaDslError> {
        if let Some(SymbolEntry::LetResolved {
            node_idx,
            value_type,
        }) = self.symbols.get(name)
        {
            return Ok((*node_idx, *value_type));
        }
        if self.let_visit.get(name) == Some(&VisitState::Visiting) {
            let mut cycle = self.let_stack.clone();
            cycle.push(name.to_owned());
            return Err(FormulaDslError::new(
                use_span,
                FormulaDslErrorKind::DataflowCycle { symbols: cycle },
            ));
        }
        self.enter_eval_depth(use_span)?;
        let Some(SymbolEntry::LetPending {
            item_idx,
            declared_ty,
        }) = self.symbols.get(name).cloned()
        else {
            self.eval_depth -= 1;
            return Err(FormulaDslError::new(
                use_span,
                FormulaDslErrorKind::UndefinedSymbol {
                    name: name.to_owned(),
                },
            ));
        };

        self.let_visit.insert(name.to_owned(), VisitState::Visiting);
        self.let_stack.push(name.to_owned());

        let ParsedItem::Let { span, expr, .. } = &program.items[item_idx] else {
            self.let_stack.pop();
            self.eval_depth -= 1;
            return Err(FormulaDslError::new(
                use_span,
                FormulaDslErrorKind::UndefinedSymbol {
                    name: name.to_owned(),
                },
            ));
        };
        let lowered = self.lower_expr(expr, program);
        self.eval_depth -= 1;
        let (node_idx, inferred_ty) = lowered?;
        if let Some(expected) = declared_ty {
            if inferred_ty != expected {
                return Err(type_mismatch(
                    *span,
                    expected.as_str(),
                    inferred_ty.as_str(),
                ));
            }
        }
        if self.nodes[node_idx].name.is_none() {
            self.nodes[node_idx].name = Some(name.to_owned());
        }

        self.let_stack.pop();
        self.let_visit.insert(name.to_owned(), VisitState::Visited);
        self.symbols.insert(
            name.to_owned(),
            SymbolEntry::LetResolved {
                node_idx,
                value_type: inferred_ty,
            },
        );
        Ok((node_idx, inferred_ty))
    }

    pub(super) fn resolve_comp_ref(
        &self,
        r: &ParsedCompRef,
    ) -> Result<ComponentId, FormulaDslError> {
        match r {
            ParsedCompRef::Literal(cid) => Ok(*cid),
            ParsedCompRef::Ident(name, span) => match self.symbols.get(name) {
                Some(SymbolEntry::BindComp { component_id }) => Ok(*component_id),
                Some(_) => Err(type_mismatch(*span, "ComponentRef bind", "non-comp symbol")),
                None => Err(FormulaDslError::new(
                    *span,
                    FormulaDslErrorKind::UndefinedSymbol { name: name.clone() },
                )),
            },
        }
    }

    pub(super) fn resolve_entity_ref(
        &self,
        r: &ParsedEntityRef,
    ) -> Result<EntityId, FormulaDslError> {
        match r {
            ParsedEntityRef::Literal(eid) => Ok(*eid),
            ParsedEntityRef::Ident(name, span) => match self.symbols.get(name) {
                Some(SymbolEntry::BindEntity { entity_id }) => Ok(*entity_id),
                Some(_) => Err(type_mismatch(*span, "EntityRef bind", "non-entity symbol")),
                None => Err(FormulaDslError::new(
                    *span,
                    FormulaDslErrorKind::UndefinedSymbol { name: name.clone() },
                )),
            },
        }
    }
}
