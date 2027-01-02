// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Project the winning reductions without retaining terminals or trivia.
//! In particular, a dense numeric field costs one record at any length.

use super::generated::{self, Binding, Capture, Reducer, Reduction, Root, Rule};
use super::{Kind, Projection, Span, kind};
use crate::usda::{
    ReadResult, ReadStats,
    arbeto::{limits, name_error},
    ast::{
        Attribute, Connection, LayerMeta, ListOpKind, MetadataEntry, MetadataValue, PrimChild,
        Value,
    },
    emit::LayerImport,
    lower::{self, LowerCtx},
    read,
};
use alloc::{
    borrow::Cow,
    vec::{self, Vec},
};
use core::num::TryFromIntError;

#[derive(Clone, Copy)]
enum Action {
    Open(Kind),
    Type { array: bool },
    Field,
    Invalid,
}

struct Record {
    action: Action,
    span: Span,
    // Index of the first descendant, or this record for a leaf.
    from: u32,
}

#[derive(Default)]
struct Statements(Vec<Record>);

impl<'s> Reducer<'s> for Statements {
    // A subtree index that cannot fit retries through the full parser
    // before any statements are emitted. Replay requires an infallible sink.
    type Error = TryFromIntError;

    fn mark(&self) -> usize {
        self.0.len()
    }

    fn rollback(&mut self, mark: usize) {
        self.0.truncate(mark);
    }

    fn capture(&mut self, m: Capture<'s>) -> Result<(), Self::Error> {
        let action = match m.binding {
            Binding::Declared => {
                // Only the declaration owns this marker. A dictionary entry
                // may contain its own array type (AOUSD Core §16.2).
                if let Some(record) = self.0[m.marks].last_mut()
                    && let Action::Type { array } = &mut record.action
                {
                    *array = m.span.end > record.span.end as usize;
                }
                return Ok(());
            }
            Binding::Component => Action::Open(Kind::ValueExpr),
            Binding::Authored if m.text.starts_with('[') => Action::Field,
            Binding::Authored => return Ok(()),
        };
        self.push(action, m.span, m.marks.start)
    }

    #[inline]
    fn finish(&mut self, m: Reduction<'s>, from: usize) -> Result<(), Self::Error> {
        // Even invalid identifiers may belong to an abandoned branch.
        // Delay errors and all type conversion until the match commits.
        let action = match m.rule {
            Rule::Ident if m.text.is_ascii() => return Ok(()),
            Rule::Ident | Rule::TypeName if name_error(m.rule, m.text).is_some() => Action::Invalid,
            // A namespaced name already has a reduction of its own.
            Rule::Name if from == self.0.len() => Action::Open(Kind::Ident),
            Rule::TypeName => Action::Type { array: false },
            name => match kind(name) {
                Some(k) => Action::Open(k),
                None => return Ok(()),
            },
        };
        // Qualified names and identifier checks stay in the statement.
        let start = if matches!(action, Action::Type { .. }) {
            self.mark()
        } else {
            from
        };
        self.push(action, m.span, start)
    }
}

impl Statements {
    fn push(
        &mut self,
        action: Action,
        span: arbeto::Span,
        from: usize,
    ) -> Result<(), TryFromIntError> {
        self.0.push(Record {
            action,
            span: Span::new(span.start as u32, span.end as u32),
            from: u32::try_from(from)?,
        });
        Ok(())
    }
}

// The compact grammar establishes array boundaries. Check the contents
// before emission can call an asset resolver. Keep successful conversions
// in source order so a large field never needs a second conversion.
enum Field {
    Native(read::PreparedValue),
    Expanded(Statements),
}

pub(in crate::usda::arbeto) struct Import<'s> {
    text: &'s str,
    statements: Statements,
    fields: vec::IntoIter<Field>,
}

pub(in crate::usda::arbeto) fn reduce(text: &str) -> Option<Import<'_>> {
    let mut statements = Statements(Vec::with_capacity(16));
    let mut parser = generated::Parser::default();
    parser
        .reduce_with_limits(Root::File, text, 0, &mut statements, limits())
        .ok()?;
    let mut fields = Vec::new();
    let mut ty = None;
    for (i, record) in statements.0.iter().enumerate() {
        match record.action {
            Action::Invalid => return None,
            Action::Type { array } => ty = array.then(|| record.span.text(text)),
            Action::Field if i == record.from as usize => {
                let span = record.span;
                let native = ty.and_then(|name| {
                    let width = read::numeric_width(name)?;
                    let (array, _) = read::scan_array::<true>(text, span.start, name, width)?;
                    (array.span == span).then_some(array)
                });
                fields.push(if let Some(array) = native {
                    Field::Native(array)
                } else {
                    let mut fallback = Statements::default();
                    parser
                        .reduce_with_limits(
                            Root::Unpack,
                            span.text(text),
                            span.start as usize,
                            &mut fallback,
                            limits(),
                        )
                        .ok()?;
                    Field::Expanded(fallback)
                });
            }
            _ => {}
        }
    }
    Some(Import {
        text,
        statements,
        fields: fields.into_iter(),
    })
}

struct Reader<'s, 'a> {
    out: Projection<'s>,
    fields: vec::IntoIter<Field>,
    lowering: LowerCtx<'s>,
    layer: LayerImport<'a>,
    order: Option<Vec<Cow<'s, str>>>,
    pending: smallvec::SmallVec<[usize; 16]>,
}

impl Import<'_> {
    pub(in crate::usda::arbeto) fn emit(self, layer: LayerImport<'_>) -> ReadResult {
        let mut reader = Reader {
            out: Projection::new(self.text, 0),
            fields: self.fields,
            lowering: LowerCtx::new(self.text, false),
            layer,
            order: None,
            pending: smallvec::SmallVec::new(),
        };
        reader.statements(
            &self.statements,
            self.statements.0.len() - 1,
            Kind::SourceFile,
        );
        debug_assert_eq!(
            reader.fields.len(),
            0,
            "every checked field must be consumed"
        );
        let stats = ReadStats {
            tokens: 0, // The generated parser needs no token lookahead buffer.
            syntax_nodes: reader.out.tree.peak(),
            numeric_arrays: reader.layer.arrays().arrays(),
            numeric_elements: reader.layer.arrays().elements(),
        };
        ReadResult {
            emitted: reader.layer.finish(reader.order.as_deref()),
            lower_diagnostics: reader.lowering.into_diagnostics(),
            parse_diagnostics: Vec::new(),
            stats,
        }
    }
}

impl<'s> Reader<'s, '_> {
    // The file, layer metadata and prim bodies only delimit statements.
    // Visit them directly in source order. Keep variants together as one
    // statement for admission and resolver order (AOUSD Core §16.2.18).
    fn statements(&mut self, nodes: &Statements, at: usize, parent: Kind) {
        let mark = self.pending.len();
        let mut i = at;
        while i > nodes.0[at].from as usize {
            self.pending.push(i - 1);
            i = nodes.0[i - 1].from as usize;
        }
        while self.pending.len() > mark {
            let index = self.pending.pop().expect("statement");
            match nodes.0[index].action {
                Action::Open(Kind::Header) => {}
                Action::Open(Kind::LayerMetadata) => {
                    self.statements(nodes, index, Kind::LayerMetadata);
                }
                Action::Open(Kind::PrimDef) => self.prim(nodes, index),
                _ => self.statement(nodes, index, parent),
            }
        }
    }

    fn prim(&mut self, nodes: &Statements, at: usize) {
        let Record { span, from, .. } = nodes.0[at];
        // The body is the final reduction of a prim. Only the optional
        // metadata block can precede it after identifier validation.
        let body = at - 1;
        debug_assert!(
            matches!(nodes.0[body].action, Action::Open(Kind::PrimBody)),
            "a prim must end with its body"
        );
        let before_body = nodes.0[body].from as usize;
        let metadata = (before_body > from as usize).then(|| before_body - 1);
        let end = nodes.0[metadata.unwrap_or(body)].span.start;
        let tokens = super::significant(self.out.text, Span::new(span.start, end));
        let mut prim = self.lowering.prim_header(span, tokens);
        if let Some(index) = metadata {
            debug_assert!(
                matches!(nodes.0[index].action, Action::Open(Kind::PrimMetadata)),
                "only metadata can precede a prim body after validation"
            );
            self.out.cursor = nodes.0[index].span.start;
            self.project(nodes, index);
            prim.metadata = self
                .lowering
                .lower_prim_metadata(self.out.tree.tree().root());
            self.out.tree.clear_statement();
        }
        self.layer.begin(&prim);
        drop(prim);
        self.statements(nodes, body, Kind::PrimBody);
        self.layer.end(span.end);
    }

    fn project(&mut self, nodes: &Statements, at: usize) {
        let Record { action, span, from } = nodes.0[at];
        let from = from as usize;
        let k = match action {
            Action::Open(k) => k,
            Action::Field if from == at => {
                match self.fields.next().expect("checked field") {
                    Field::Native(value) => self.out.insert_array(value, self.layer.arrays()),
                    Field::Expanded(fallback) => self.project(&fallback, fallback.0.len() - 1),
                }
                return;
            }
            Action::Field => {
                if !self.out.prepare_array(span, self.layer.arrays()) {
                    self.project(nodes, at - 1);
                }
                return;
            }
            Action::Invalid | Action::Type { .. } => {
                unreachable!("checked before emission")
            }
        };
        if self.out.try_leaf(k, span) {
            return;
        }
        // Jump over whole subtrees to visit siblings in source order.
        let mark = self.pending.len();
        let mut i = at;
        let mut ty = None;
        while i > from {
            i -= 1;
            let child = &nodes.0[i];
            match child.action {
                Action::Type { array } => ty = array.then(|| child.span.text(self.out.text)),
                _ => self.pending.push(i),
            }
            i = child.from as usize;
        }
        self.out.open(k, span.start, ty);
        // These lowerers read only their named children. The grammar
        // already checked the separators, delimiters and intervening trivia.
        let entries_only = matches!(
            k,
            Kind::PrimMetadata
                | Kind::DictionaryValue
                | Kind::SubLayersList
                | Kind::RelocatesMap
                | Kind::TimeSampleMap
                | Kind::ArrayValue
                | Kind::TupleValue
        );
        while self.pending.len() > mark {
            let index = self.pending.pop().expect("child");
            if entries_only {
                self.out.cursor = nodes.0[index].span.start;
            }
            self.project(nodes, index);
        }
        if entries_only {
            self.out.cursor = span.end;
        }
        self.out.close(k, span.end);
    }

    // Unmodified declarations start at their type. A simple name or a
    // namespaced name follows immediately in the reduction list. Check the
    // entire tail before lowering anything that could emit a diagnostic.
    fn plain_attribute(&mut self, records: &[Record], span: Span) -> Option<Attribute<'s>> {
        let [ty, name, tail @ ..] = records else {
            return None;
        };
        let Action::Type { array: is_array } = ty.action else {
            return None;
        };
        if ty.span.start != span.start
            || !matches!(
                name.action,
                Action::Open(Kind::Ident | Kind::NamespacedName)
            )
        {
            return None;
        }
        let type_name = lower::current_type_name(ty.span.text(self.out.text));
        let mut default = None;
        let mut connection = None;
        match tail {
            [] => {}
            [value] if matches!(value.action, Action::Open(Kind::ValueExpr)) => {
                default = Some(self.lowering.scalar(value.span));
            }
            // Leave the field in place until we know it is native. Expanded
            // fields still need projection, with the same source ordinal.
            [field] if is_array && matches!(field.action, Action::Field) => {
                if !matches!(self.fields.as_slice().first(), Some(Field::Native(_))) {
                    return None;
                }
                let Some(Field::Native(array)) = self.fields.next() else {
                    unreachable!("checked native field")
                };
                self.layer
                    .arrays()
                    .insert(read::PreparedKey::new(span.start, None), array);
                default = Some(Value::Array(Vec::new()));
            }
            [.., tuple, value]
                if !is_array
                    && matches!(tuple.action, Action::Open(Kind::TupleValue))
                    && matches!(value.action, Action::Open(Kind::ValueExpr)) =>
            {
                let width = read::numeric_width(type_name)?;
                let (prepared, _) =
                    read::numeric_tuple(self.out.text, tuple.span.start, type_name, width)?;
                if prepared.span != value.span {
                    return None;
                }
                self.layer
                    .arrays()
                    .insert(read::PreparedKey::new(span.start, None), prepared);
                default = Some(Value::Tuple(Vec::new()));
            }
            [leaf, parent] => match (leaf.action, parent.action) {
                (Action::Open(Kind::AssetRef | Kind::PathRef), Action::Open(Kind::ValueExpr)) => {
                    default = Some(self.lowering.scalar(leaf.span));
                }
                (Action::Open(Kind::PathRef), Action::Open(Kind::ConnectionSuffix)) => {
                    connection = Some(Connection {
                        span,
                        op: ListOpKind::Explicit,
                        targets: alloc::vec![self.lowering.lower_path_ref_span(leaf.span, false)],
                    });
                }
                _ => return None,
            },
            _ => return None,
        }
        Some(Attribute {
            span,
            custom: false,
            uniform: false,
            type_name,
            is_array,
            name: name.span.text(self.out.text),
            default,
            connection,
            time_samples: None,
            spline: None,
            spline_custom_data: Vec::new(),
            metadata: Vec::new(),
        })
    }

    // A winning layer entry can be a bare comment or an assigned scalar.
    // Leave list operations and compound values to the ordinary lowerer.
    fn plain_metadata(&mut self, records: &[Record], span: Span) -> Option<LayerMeta<'s>> {
        let text = span.text(self.out.text);
        let (key, value) = match records {
            [] if text.starts_with(['"', '\'']) => ("comment", span),
            [value] if matches!(value.action, Action::Open(Kind::ValueExpr)) => {
                let key = &text[..crate::usda::lexer::identifier_len(text)];
                if key.is_empty() || crate::usda::parser::is_list_op_keyword(key) {
                    return None;
                }
                (key, value.span)
            }
            _ => return None,
        };
        Some(LayerMeta::Custom(MetadataEntry {
            span,
            key,
            op: ListOpKind::Explicit,
            value: MetadataValue::Value(self.lowering.scalar(value)),
        }))
    }

    // A separator belongs to the surrounding body. Start the next
    // statement at its first token, and release it as soon as it closes.
    fn statement(&mut self, nodes: &Statements, index: usize, parent: Kind) {
        let Record { action, span, from } = nodes.0[index];
        if matches!(action, Action::Open(Kind::LayerMetaEntry))
            && let Some(entry) = self.plain_metadata(&nodes.0[from as usize..index], span)
        {
            self.layer.metadata(&[entry]);
            return;
        }
        if matches!(action, Action::Open(Kind::AttributeDef))
            && let Some(attr) = self.plain_attribute(&nodes.0[from as usize..index], span)
        {
            self.layer.statement(&PrimChild::Attribute(attr));
            return;
        }
        self.out.cursor = span.start;
        self.project(nodes, index);
        let node = self.out.tree.tree().root();
        if parent == Kind::LayerMetadata {
            if let Some(entry) = self.lowering.lower_layer_item(node) {
                self.layer.metadata(&[entry]);
            }
        } else if parent == Kind::SourceFile && node.kind() == Kind::ReorderStmt {
            self.order = Some(self.lowering.lower_name_list_from_reorder(node));
        } else if let Some(stmt) = self.lowering.lower_child(node) {
            self.layer.statement(&stmt);
            self.lowering.finish_statement();
        }
        self.out.tree.clear_statement();
    }
}
