//! Impulse trigger and sink lowering (`on` blocks, `SetVar`, `SetField`, `SetNodeActive` · s-911).
//!
//! Guarantees:
//! - Validates Impulse trigger operands (`OnButtonPress`/`OnPulse`/`OnTimer`/`OnGrabStart`/
//!   `OnGrabEnd`/`OnContactEnter`/`OnContactExit`/`OnGazeEnter`/`OnGazeExit`) and chains sink
//!   statements deterministically via `impulse_in`.
//! - Permits `SetVar -> StateVar` feedback edges without triggering Dataflow cycle errors.
//!
//! Non-guarantees:
//! - Dataflow declaration collection or canonical ID assignment (see [`super::lower`] / [`super::canonical`]).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_field_id;

use super::super::super::super::kernel::MAX_DELAY_DURATION_SEC;
use super::super::super::formula_types::{FormulaOp, FormulaValue, FormulaValueType};
use super::super::error::{FormulaDslError, FormulaDslErrorKind, FormulaDslSpan};
use super::super::fields::{is_forbidden_write_field, resolve_field_id, validate_write_type};
use super::super::syntax::{
    ParsedExprKind, ParsedImpulseStmt, ParsedProgram, ParsedPulseArg, ParsedTrigger, ParsedUnaryOp,
};
use super::expr::type_mismatch;
use super::lower::{DraftNode, LowerCtx, SymbolEntry};

impl LowerCtx {
    pub(super) fn lower_trigger(
        &mut self,
        span: FormulaDslSpan,
        trigger: &ParsedTrigger,
        program: &ParsedProgram,
    ) -> Result<usize, FormulaDslError> {
        match trigger {
            ParsedTrigger::Button { target } => {
                let cid = self.resolve_comp_ref(target)?;
                let mut node = DraftNode::blank(FormulaOp::OnButtonPress, FormulaValueType::Bool);
                node.in_a_ext_comp = cid;
                self.push_node(node, span)
            }
            ParsedTrigger::Pulse { arg } => match arg {
                None => {
                    let mut node = DraftNode::blank(FormulaOp::OnPulse, FormulaValueType::Bool);
                    node.const_value = FormulaValue::I32(0);
                    self.push_node(node, span)
                }
                Some(ParsedPulseArg::InitialCount(c)) => {
                    let mut node = DraftNode::blank(FormulaOp::OnPulse, FormulaValueType::Bool);
                    node.const_value = FormulaValue::I32(*c as i32);
                    self.push_node(node, span)
                }
                Some(ParsedPulseArg::Ident(name, id_span)) => match self.symbols.get(name) {
                    Some(SymbolEntry::BindCompField {
                        component_id,
                        field_id,
                        ..
                    }) if *field_id == edit_field_id::UI_BUTTON_PULSE => {
                        let mut node =
                            DraftNode::blank(FormulaOp::OnButtonPress, FormulaValueType::Bool);
                        node.in_a_ext_comp = *component_id;
                        self.push_node(node, span)
                    }
                    Some(SymbolEntry::BindComp { component_id }) => {
                        let mut node =
                            DraftNode::blank(FormulaOp::OnButtonPress, FormulaValueType::Bool);
                        node.in_a_ext_comp = *component_id;
                        self.push_node(node, span)
                    }
                    Some(_) => Err(type_mismatch(
                        *id_span,
                        "UI_BUTTON_PULSE or ComponentRef bind",
                        "non-button symbol",
                    )),
                    None => Err(FormulaDslError::new(
                        *id_span,
                        FormulaDslErrorKind::UndefinedSymbol { name: name.clone() },
                    )),
                },
            },
            ParsedTrigger::Timer { period } => {
                if let ParsedExprKind::FloatLit(sec) = period.kind {
                    let mut node = DraftNode::blank(FormulaOp::OnTimer, FormulaValueType::Bool);
                    node.const_value = FormulaValue::F32(sec);
                    self.push_node(node, span)
                } else {
                    let (idx, ty) = self.lower_expr(period, program)?;
                    if ty != FormulaValueType::F32 {
                        return Err(type_mismatch(period.span, "F32", ty.as_str()));
                    }
                    let mut node = DraftNode::blank(FormulaOp::OnTimer, FormulaValueType::Bool);
                    node.in_a_node = Some(idx);
                    self.push_node(node, span)
                }
            }
            ParsedTrigger::GrabStart { target } => {
                let eid = self.resolve_entity_ref(target)?;
                let mut node = DraftNode::blank(FormulaOp::OnGrabStart, FormulaValueType::Bool);
                node.source_entity = eid;
                self.push_node(node, span)
            }
            ParsedTrigger::GrabEnd { target } => {
                let eid = self.resolve_entity_ref(target)?;
                let mut node = DraftNode::blank(FormulaOp::OnGrabEnd, FormulaValueType::Bool);
                node.source_entity = eid;
                self.push_node(node, span)
            }
            ParsedTrigger::ContactEnter { target } => {
                let eid = self.resolve_entity_ref(target)?;
                let mut node = DraftNode::blank(FormulaOp::OnContactEnter, FormulaValueType::Bool);
                node.source_entity = eid;
                self.push_node(node, span)
            }
            ParsedTrigger::ContactExit { target } => {
                let eid = self.resolve_entity_ref(target)?;
                let mut node = DraftNode::blank(FormulaOp::OnContactExit, FormulaValueType::Bool);
                node.source_entity = eid;
                self.push_node(node, span)
            }
            ParsedTrigger::GazeEnter { target } => {
                let eid = self.resolve_entity_ref(target)?;
                let mut node = DraftNode::blank(FormulaOp::OnGazeEnter, FormulaValueType::Bool);
                node.source_entity = eid;
                self.push_node(node, span)
            }
            ParsedTrigger::GazeExit { target } => {
                let eid = self.resolve_entity_ref(target)?;
                let mut node = DraftNode::blank(FormulaOp::OnGazeExit, FormulaValueType::Bool);
                node.source_entity = eid;
                self.push_node(node, span)
            }
        }
    }

    pub(super) fn lower_impulse_chain(
        &mut self,
        parent_impulse: usize,
        parent_slot: u8,
        stmts: &[ParsedImpulseStmt],
        program: &ParsedProgram,
    ) -> Result<(), FormulaDslError> {
        let Some((first, rest)) = stmts.split_first() else {
            return Ok(());
        };
        match first {
            ParsedImpulseStmt::AssignVar { .. }
            | ParsedImpulseStmt::SetField { .. }
            | ParsedImpulseStmt::SetNodeActive { .. } => {
                let sink_idx = self.lower_sink_stmt(parent_impulse, parent_slot, first, program)?;
                self.lower_impulse_chain(sink_idx, 0, rest, program)
            }
            ParsedImpulseStmt::Block { span, stmts: inner } => {
                if rest.is_empty() {
                    self.lower_impulse_chain(parent_impulse, parent_slot, inner, program)
                } else {
                    let mut seq = DraftNode::blank(FormulaOp::Sequence, FormulaValueType::Bool);
                    seq.impulse_in_node = Some(parent_impulse);
                    seq.impulse_in_slot = parent_slot;
                    let seq_idx = self.push_node(seq, *span)?;
                    self.lower_impulse_chain(seq_idx, 0, inner, program)?;
                    self.lower_impulse_chain(seq_idx, 1, rest, program)
                }
            }
            ParsedImpulseStmt::If { span, .. }
            | ParsedImpulseStmt::Delay { span, .. }
            | ParsedImpulseStmt::Sequence { span, .. } => {
                if rest.is_empty() {
                    self.lower_flow_stmt(parent_impulse, parent_slot, first, program)
                } else {
                    let mut seq = DraftNode::blank(FormulaOp::Sequence, FormulaValueType::Bool);
                    seq.impulse_in_node = Some(parent_impulse);
                    seq.impulse_in_slot = parent_slot;
                    let seq_idx = self.push_node(seq, *span)?;
                    self.lower_flow_stmt(seq_idx, 0, first, program)?;
                    self.lower_impulse_chain(seq_idx, 1, rest, program)
                }
            }
        }
    }

    fn lower_flow_stmt(
        &mut self,
        parent_impulse: usize,
        parent_slot: u8,
        stmt: &ParsedImpulseStmt,
        program: &ParsedProgram,
    ) -> Result<(), FormulaDslError> {
        match stmt {
            ParsedImpulseStmt::If {
                span,
                cond,
                then_stmts,
                else_stmts,
            } => {
                let (cond_idx, cond_ty) = self.lower_expr(cond, program)?;
                if cond_ty != FormulaValueType::Bool {
                    return Err(type_mismatch(cond.span, "Bool", cond_ty.as_str()));
                }
                let mut node = DraftNode::blank(FormulaOp::If, FormulaValueType::Bool);
                node.impulse_in_node = Some(parent_impulse);
                node.impulse_in_slot = parent_slot;
                node.in_a_node = Some(cond_idx);
                let if_idx = self.push_node(node, *span)?;
                self.lower_impulse_chain(if_idx, 0, then_stmts, program)?;
                self.lower_impulse_chain(if_idx, 1, else_stmts, program)
            }
            ParsedImpulseStmt::Delay {
                span,
                duration,
                stmts,
            } => {
                let mut node = DraftNode::blank(FormulaOp::Delay, FormulaValueType::F32);
                node.impulse_in_node = Some(parent_impulse);
                node.impulse_in_slot = parent_slot;
                match &duration.kind {
                    ParsedExprKind::FloatLit(sec) => {
                        validate_delay_const(duration.span, *sec)?;
                        node.const_value = FormulaValue::F32(*sec);
                    }
                    ParsedExprKind::Unary {
                        op: ParsedUnaryOp::Neg,
                        operand,
                    } => match operand.kind {
                        ParsedExprKind::FloatLit(sec) => {
                            validate_delay_const(duration.span, -sec)?;
                            node.const_value = FormulaValue::F32(-sec);
                        }
                        _ => {
                            let (dur_idx, dur_ty) = self.lower_expr(duration, program)?;
                            if dur_ty != FormulaValueType::F32 {
                                return Err(type_mismatch(duration.span, "F32", dur_ty.as_str()));
                            }
                            node.in_a_node = Some(dur_idx);
                        }
                    },
                    _ => {
                        let (dur_idx, dur_ty) = self.lower_expr(duration, program)?;
                        if dur_ty != FormulaValueType::F32 {
                            return Err(type_mismatch(duration.span, "F32", dur_ty.as_str()));
                        }
                        node.in_a_node = Some(dur_idx);
                    }
                }
                let delay_idx = self.push_node(node, *span)?;
                self.lower_impulse_chain(delay_idx, 0, stmts, program)
            }
            ParsedImpulseStmt::Sequence { span, stmts } => {
                let mut node = DraftNode::blank(FormulaOp::Sequence, FormulaValueType::Bool);
                node.impulse_in_node = Some(parent_impulse);
                node.impulse_in_slot = parent_slot;
                let seq_idx = self.push_node(node, *span)?;
                if let Some((first, rest)) = stmts.split_first() {
                    self.lower_impulse_chain(seq_idx, 0, std::slice::from_ref(first), program)?;
                    self.lower_impulse_chain(seq_idx, 1, rest, program)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn lower_sink_stmt(
        &mut self,
        prev_impulse: usize,
        prev_slot: u8,
        stmt: &ParsedImpulseStmt,
        program: &ParsedProgram,
    ) -> Result<usize, FormulaDslError> {
        match stmt {
            ParsedImpulseStmt::AssignVar {
                span,
                var_name,
                expr,
            } => {
                let (var_node, var_ty) = match self.symbols.get(var_name) {
                    Some(SymbolEntry::StateVar {
                        node_idx,
                        value_type,
                    }) => (*node_idx, *value_type),
                    Some(_) => {
                        return Err(FormulaDslError::new(
                            *span,
                            FormulaDslErrorKind::InvalidAssignmentTarget {
                                name: var_name.clone(),
                            },
                        ));
                    }
                    None => {
                        return Err(FormulaDslError::new(
                            *span,
                            FormulaDslErrorKind::UndefinedSymbol {
                                name: var_name.clone(),
                            },
                        ));
                    }
                };
                let (val_idx, val_ty) = self.lower_expr(expr, program)?;
                if val_ty != var_ty {
                    return Err(type_mismatch(*span, var_ty.as_str(), val_ty.as_str()));
                }
                let mut node = DraftNode::blank(FormulaOp::SetVar, var_ty);
                node.impulse_in_node = Some(prev_impulse);
                node.impulse_in_slot = prev_slot;
                node.in_a_node = Some(val_idx);
                node.target_var_node = Some(var_node);
                self.push_node(node, *span)
            }
            ParsedImpulseStmt::SetField {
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
                let mut node = DraftNode::blank(FormulaOp::SetField, val_ty);
                node.impulse_in_node = Some(prev_impulse);
                node.impulse_in_slot = prev_slot;
                node.in_a_node = Some(val_idx);
                node.target_ext_comp = target_cid;
                node.target_field_id = field_id;
                node.field_channel = *channel;
                self.push_node(node, *span)
            }
            ParsedImpulseStmt::SetNodeActive { span, target, expr } => {
                let target_eid = self.resolve_entity_ref(target)?;
                let (val_idx, val_ty) = self.lower_expr(expr, program)?;
                if val_ty != FormulaValueType::Bool {
                    return Err(type_mismatch(expr.span, "Bool", val_ty.as_str()));
                }
                let mut node = DraftNode::blank(FormulaOp::SetNodeActive, FormulaValueType::Bool);
                node.impulse_in_node = Some(prev_impulse);
                node.impulse_in_slot = prev_slot;
                node.in_a_node = Some(val_idx);
                node.target_entity = target_eid;
                self.push_node(node, *span)
            }
            _ => unreachable!("lower_sink_stmt only handles sink statements"),
        }
    }
}

fn validate_delay_const(span: FormulaDslSpan, sec: f32) -> Result<(), FormulaDslError> {
    if !sec.is_finite() || sec < 0.0 || sec > MAX_DELAY_DURATION_SEC {
        return Err(FormulaDslError::new(
            span,
            FormulaDslErrorKind::InvalidLiteral {
                detail: "delay duration must be in 0.0..=3600.0 seconds",
            },
        ));
    }
    Ok(())
}
