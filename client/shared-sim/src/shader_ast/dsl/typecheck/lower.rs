//! Declaration collection, cycle-checked `let` resolution, and `surface` lowering (s-1048).
//!
//! Guarantees:
//! - Rejects duplicate/undefined symbols, pure DAG cycles, invalid `param` defaults,
//!   and budget overflows (`MAX_SHADER_NODES` / `MAX_SHADER_PARAMS` / `MAX_SHADER_TEX_SLOTS` /
//!   `MAX_SHADER_SAMPLES`) fail-closed with 1-based spans.
//! - Rejects multiple `surface` blocks, missing `albedo`, duplicate or unknown `surface` fields.
//!
//! Non-guarantees:
//! - Built-in function typechecking (see [`super::builtins`]) or canonical ordering (see [`super::canonical`]).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use crate::scene_store::ComponentId;

use super::super::super::budget::{
    MAX_SHADER_NODES, MAX_SHADER_PARAMS, MAX_SHADER_SAMPLES, MAX_SHADER_TEX_SLOTS,
};
use super::super::super::graph::ShaderGraph;
use super::super::super::types::{ShaderOp, ShaderValueType};
use super::super::error::{
    ShaderDslError, ShaderDslErrorKind, ShaderDslSpan, MAX_SHADER_DSL_EXPR_DEPTH,
};
use super::super::syntax::{ParsedItem, ParsedProgram, ParsedSurfaceField};
use super::expr::{eval_param_default, type_mismatch};

const DEFAULT_PARAM_RANGE: [f32; 4] = [0.0, 1.0, 0.0, 0.0];

/// Typecheck and lower a [`ParsedProgram`] into a canonical [`ShaderGraph`].
pub(in super::super) fn lower_program(
    program: &ParsedProgram,
) -> Result<ShaderGraph, ShaderDslError> {
    let mut ctx = LowerCtx::default();
    ctx.collect_declarations(program)?;
    ctx.lower_all(program)?;
    ctx.finalize_canonical_graph()
}

#[derive(Clone, Debug)]
pub(super) enum SymbolEntry {
    Param {
        node_idx: usize,
        value_type: ShaderValueType,
    },
    Tex {
        node_idx: usize,
    },
    LetPending {
        item_idx: usize,
        declared_ty: Option<ShaderValueType>,
    },
    LetResolved {
        node_idx: usize,
        value_type: ShaderValueType,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Visiting,
    Visited,
}

#[derive(Clone, Debug)]
pub(super) struct DraftNode {
    pub(super) name: Option<String>,
    pub(super) op: ShaderOp,
    pub(super) value_type: ShaderValueType,
    pub(super) inputs: [Option<usize>; 4],
    pub(super) const_f32x4: [f32; 4],
    pub(super) param_range: [f32; 4],
    pub(super) param_u32: u32,
    pub(super) texture_ref: ComponentId,
}

impl DraftNode {
    pub(super) fn blank(op: ShaderOp, value_type: ShaderValueType) -> Self {
        Self {
            name: None,
            op,
            value_type,
            inputs: [None; 4],
            const_f32x4: [0.0; 4],
            param_range: DEFAULT_PARAM_RANGE,
            param_u32: 0,
            texture_ref: 0,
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
    param_count: usize,
    tex_count: usize,
    sample_count: usize,
    surface_seen: bool,
}

impl LowerCtx {
    pub(super) fn enter_eval_depth(&mut self, span: ShaderDslSpan) -> Result<(), ShaderDslError> {
        self.eval_depth += 1;
        if self.eval_depth > MAX_SHADER_DSL_EXPR_DEPTH {
            self.eval_depth -= 1;
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::ExprDepthExceeded {
                    max: MAX_SHADER_DSL_EXPR_DEPTH,
                },
            ));
        }
        Ok(())
    }

    pub(super) fn push_node(
        &mut self,
        node: DraftNode,
        span: ShaderDslSpan,
    ) -> Result<usize, ShaderDslError> {
        if self.nodes.len() >= MAX_SHADER_NODES {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::NodeBudgetExceeded {
                    count: self.nodes.len() + 1,
                    max: MAX_SHADER_NODES,
                },
            ));
        }
        let sample_cost = node.op.texture_sample_cost();
        if sample_cost > 0 {
            let next_samples = self.sample_count.saturating_add(sample_cost);
            if next_samples > MAX_SHADER_SAMPLES {
                return Err(ShaderDslError::new(
                    span,
                    ShaderDslErrorKind::SampleBudgetExceeded {
                        count: next_samples,
                        max: MAX_SHADER_SAMPLES,
                    },
                ));
            }
            self.sample_count = next_samples;
        }
        let idx = self.nodes.len();
        self.nodes.push(node);
        Ok(idx)
    }

    fn collect_declarations(&mut self, program: &ParsedProgram) -> Result<(), ShaderDslError> {
        for (item_idx, item) in program.items.iter().enumerate() {
            match item {
                ParsedItem::Param {
                    span,
                    name,
                    ty,
                    default_expr,
                    range,
                } => {
                    self.ensure_unique(name, *span)?;
                    let op = match ty {
                        ShaderValueType::Float => ShaderOp::ParamFloat,
                        ShaderValueType::Color => ShaderOp::ParamColor,
                        ShaderValueType::Vec4 => ShaderOp::ParamVec4,
                        other => {
                            return Err(type_mismatch(
                                *span,
                                "Float, Color, or Vec4",
                                other.as_str(),
                            ));
                        }
                    };
                    let next_params = self.param_count.saturating_add(1);
                    if next_params > MAX_SHADER_PARAMS {
                        return Err(ShaderDslError::new(
                            *span,
                            ShaderDslErrorKind::ParamBudgetExceeded {
                                count: next_params,
                                max: MAX_SHADER_PARAMS,
                            },
                        ));
                    }
                    self.param_count = next_params;
                    let default_val = eval_param_default(default_expr, *ty)?;
                    let mut node = DraftNode::blank(op, *ty);
                    node.name = Some(name.clone());
                    node.const_f32x4 = default_val;
                    node.param_range = range.unwrap_or(DEFAULT_PARAM_RANGE);
                    let node_idx = self.push_node(node, *span)?;
                    self.symbols.insert(
                        name.clone(),
                        SymbolEntry::Param {
                            node_idx,
                            value_type: *ty,
                        },
                    );
                }
                ParsedItem::Tex {
                    span,
                    name,
                    default_texture_ref,
                } => {
                    self.ensure_unique(name, *span)?;
                    let next_tex = self.tex_count.saturating_add(1);
                    if next_tex > MAX_SHADER_TEX_SLOTS {
                        return Err(ShaderDslError::new(
                            *span,
                            ShaderDslErrorKind::TexSlotBudgetExceeded {
                                count: next_tex,
                                max: MAX_SHADER_TEX_SLOTS,
                            },
                        ));
                    }
                    self.tex_count = next_tex;
                    let mut node =
                        DraftNode::blank(ShaderOp::ParamTexture, ShaderValueType::Texture2D);
                    node.name = Some(name.clone());
                    node.texture_ref = *default_texture_ref;
                    let node_idx = self.push_node(node, *span)?;
                    self.symbols
                        .insert(name.clone(), SymbolEntry::Tex { node_idx });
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
                ParsedItem::Surface { .. } => {}
            }
        }
        Ok(())
    }

    fn ensure_unique(&self, name: &str, span: ShaderDslSpan) -> Result<(), ShaderDslError> {
        if self.symbols.contains_key(name) {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::DuplicateSymbol {
                    name: name.to_owned(),
                },
            ));
        }
        Ok(())
    }

    fn lower_all(&mut self, program: &ParsedProgram) -> Result<(), ShaderDslError> {
        for item in &program.items {
            if let ParsedItem::Let { name, span, .. } = item {
                self.resolve_let(name, *span, program)?;
            }
        }
        for item in &program.items {
            if let ParsedItem::Surface { span, fields } = item {
                self.lower_surface(*span, fields, program)?;
            }
        }
        Ok(())
    }

    fn lower_surface(
        &mut self,
        span: ShaderDslSpan,
        fields: &[ParsedSurfaceField],
        program: &ParsedProgram,
    ) -> Result<(), ShaderDslError> {
        if self.surface_seen {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidSurface {
                    detail: "multiple surface blocks are not allowed".to_owned(),
                },
            ));
        }
        self.surface_seen = true;

        let mut inputs = [None; 4];
        for field in fields {
            let (port, expected_ty) = match field.name.as_str() {
                "albedo" => (0usize, ShaderValueType::Color),
                "emission" => (1usize, ShaderValueType::Color),
                "alpha" => (2usize, ShaderValueType::Float),
                "normal" => (3usize, ShaderValueType::Vec3),
                other => {
                    return Err(ShaderDslError::new(
                        field.span,
                        ShaderDslErrorKind::InvalidSurface {
                            detail: format!(
                                "unknown surface field '{other}' (expected albedo, emission, alpha, or normal)"
                            ),
                        },
                    ));
                }
            };
            if inputs[port].is_some() {
                return Err(ShaderDslError::new(
                    field.span,
                    ShaderDslErrorKind::InvalidSurface {
                        detail: format!("duplicate surface field '{}'", field.name),
                    },
                ));
            }
            let (expr_idx, expr_ty) = self.lower_expr(&field.expr, program)?;
            if expr_ty != expected_ty {
                return Err(type_mismatch(
                    field.expr.span,
                    expected_ty.as_str(),
                    expr_ty.as_str(),
                ));
            }
            inputs[port] = Some(expr_idx);
        }

        if inputs[0].is_none() {
            return Err(ShaderDslError::new(
                span,
                ShaderDslErrorKind::InvalidSurface {
                    detail: "surface block requires 'albedo: Color'".to_owned(),
                },
            ));
        }

        let mut node = DraftNode::blank(ShaderOp::SurfaceOut, ShaderValueType::SurfaceOutput);
        node.name = Some("surface".to_owned());
        node.inputs = inputs;
        self.push_node(node, span)?;
        Ok(())
    }

    pub(super) fn resolve_let(
        &mut self,
        name: &str,
        use_span: ShaderDslSpan,
        program: &ParsedProgram,
    ) -> Result<(usize, ShaderValueType), ShaderDslError> {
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
            return Err(ShaderDslError::new(
                use_span,
                ShaderDslErrorKind::CycleDetected { symbols: cycle },
            ));
        }
        if self.let_stack.len() >= MAX_SHADER_NODES {
            return Err(ShaderDslError::new(
                use_span,
                ShaderDslErrorKind::NodeBudgetExceeded {
                    count: self.let_stack.len() + 1,
                    max: MAX_SHADER_NODES,
                },
            ));
        }
        let Some(SymbolEntry::LetPending {
            item_idx,
            declared_ty,
        }) = self.symbols.get(name).cloned()
        else {
            return Err(ShaderDslError::new(
                use_span,
                ShaderDslErrorKind::UndefinedSymbol {
                    name: name.to_owned(),
                },
            ));
        };

        self.let_visit.insert(name.to_owned(), VisitState::Visiting);
        self.let_stack.push(name.to_owned());

        let ParsedItem::Let { span, expr, .. } = &program.items[item_idx] else {
            self.let_stack.pop();
            return Err(ShaderDslError::new(
                use_span,
                ShaderDslErrorKind::UndefinedSymbol {
                    name: name.to_owned(),
                },
            ));
        };
        let saved_eval_depth = self.eval_depth;
        self.eval_depth = 0;
        let lowered = self.lower_expr(expr, program);
        self.eval_depth = saved_eval_depth;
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
}
