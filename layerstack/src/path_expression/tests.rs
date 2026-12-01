// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::{format, string::String, vec::Vec};

use super::*;
use crate::doc::InMemoryStore;
use crate::path::{PropertyPath, TargetPath};

fn text(input: &str) -> String {
    PathExpression::parse(input)
        .unwrap_or_else(|e| panic!("{input:?}: {e}"))
        .text()
}

/// Text round trips as `SdfPathExpression::GetText` writes it; each pair
/// was checked against OpenUSD 26.11.
#[test]
fn text_matches_openusd() {
    for (input, expected) in [
        ("/A{isa:Mesh}", "/A{isa:\"Mesh\"}"),
        ("//{isa:Mesh,Xform}", "//{isa:\"Mesh\",\"Xform\"}"),
        (
            "//{kind(component, strict=true)}",
            "//{kind(\"component\", strict=1)}",
        ),
        ("//{abstract:false}", "//{abstract:0}"),
        ("//{a:1.5}", "//{a:1.5}"),
        ("//{a:1e5}", "//{a:100000}"),
        ("//{a:1e15}", "//{a:1e15}"),
        ("//{a:1e-7}", "//{a:1e-7}"),
        ("//{a:-3}", "//{a:-3}"),
        ("//{a:inf}", "//{a:inf}"),
        ("//{a:-inf}", "//{a:-inf}"),
        ("//{a:\"x y\"}", "//{a:\"x y\"}"),
        ("//{a:'q\"'}", "//{a:'q\"'}"),
        ("//{a:}", "//{a:\"\"}"),
        ("//{a(1, b=2.0)}", "//{a(1, b=2)}"),
        ("//{a()}", "//{a(\"\")}"),
        ("//{a (x)}", "//{a(\"x\")}"),
        ("//{a(x,)}", "//{a(\"x\", \"\")}"),
        ("//{a(b=c,d=e)}", "//{a(b=\"c\", d=\"e\")}"),
        (
            "//{a:99999999999999999999}",
            "//{a:\"99999999999999999999\"}",
        ),
        ("//{a:x\\ty}", "//{a:\"x\\ty\"}"),
        ("//{a:-}", "//{a:\"-\"}"),
        ("//{a:infinity}", "//{a:\"infinity\"}"),
        ("//{a:true,false}", "//{a:1,0}"),
        ("//{a:x=y}", "//{a:\"x=y\"}"),
        ("//{a:a/b.c*}", "//{a:\"a/b.c*\"}"),
        ("//{a:\"line\\nnext\"}", "//{a:\"\"\"line\nnext\"\"\"}"),
        ("//{nota}", "//{nota}"),
        ("//{not a and b or c}", "//{not a and b or c}"),
        ("//{a b}", "//{a b}"),
        ("//{(a or b) c}", "//{(a or b) c}"),
        ("//{not not a}", "//{not not a}"),
        ("//{not(a)}", "//{not a}"),
        ("//{a and (b and c)}", "//{a and (b and c)}"),
        ("//{a or b and c}", "//{a or b and c}"),
        ("//{(a)}", "//{a}"),
        ("/A.b:c*", "/A.b:c*"),
        ("/A//*.x", "/A//*.x"),
        ("//", "//"),
        ("/", "/"),
        (".", "."),
        (".//", ".//"),
        ("..", ".."),
        ("../..//A", "../..//A"),
        ("A/B", "A/B"),
        ("A*/B", "A*/B"),
        ("A", "A"),
        ("A.b", "A.b"),
        ("..//", "..//"),
        ("../A", "../A"),
        (".//A", ".//A"),
        ("{a}", "{a}"),
        (".//{x}", ".//{x}"),
        ("..//{x}", "..//{x}"),
        ("/A[a-]", "/A[a-]"),
        ("/A[!a]", "/A[!a]"),
        ("/A[!]", "/A[!]"),
        ("%/A/B:c", "%/A/B:c"),
        ("%:c", "%:c"),
        ("%..:c", "%..:c"),
        ("%../X:c", "%../X:c"),
        ("%_", "%_"),
        ("/A//B//", "/A//B//"),
        ("/A//{a}/B", "/A//{a}/B"),
        ("/A?/B.[xy]*", "/A?/B.[xy]*"),
        ("/A{a}.b", "/A{a}.b"),
        ("/A.{a}", "/A.{a}"),
        ("/A//{a}", "/A//{a}"),
        ("//{a}.x", "//{a}.x"),
        ("/A/{a}", "/A/{a}"),
        ("/A/B{a}//", "/A/B{a}//"),
        ("/A/B*[0-9]/C{a}", "/A/B*[0-9]/C{a}"),
        ("/*.*", "/*.*"),
        ("/_A", "/_A"),
        ("/1A", "/1A"),
        ("~//", ""),
        ("~ /A", "~/A"),
        ("(/A)", "/A"),
        ("/A + ~(/B & /C) - /D", "/A + ~(/B & /C) - /D"),
        ("/A- /B", "/A - /B"),
        ("/A -/B", "/A - /B"),
        ("/A  +  /B", "/A + /B"),
        ("/A\t/B", "/A /B"),
        ("/A\n/B", "/A"),
        ("/A\r\n", "/A"),
        ("/A \n junk", "/A"),
        ("/A /B", "/A /B"),
        ("/A&/B", "/A & /B"),
        ("(/A /B) & /C", "/A /B & /C"),
        ("/A (/B & /C)", "/A (/B & /C)"),
        ("(/A - /B) - /C", "/A - /B - /C"),
        ("/A - (/B - /C)", "/A - (/B - /C)"),
        ("~(/A /B)", "~(/A /B)"),
        ("~(~/A)", "/A"),
        ("(/A + /B) & /C", "/A + /B & /C"),
        ("(/A - /B) & /C", "(/A - /B) & /C"),
        ("(/A + /B) /C", "(/A + /B) /C"),
        ("/A + (/B + /C)", "/A + (/B + /C)"),
        ("", ""),
    ] {
        assert_eq!(text(input), expected, "{input:?}");
    }
}

/// Text OpenUSD 26.11 rejects.
#[test]
fn ill_formed_text_is_rejected() {
    for input in [
        "/Café",
        "/A/Café*",
        "/A//.x",
        "/A/B/.x",
        "//{a:1.}",
        "//{a:12abc}",
        "//{a:1e}",
        "//{a(c=3,1)}",
        "%_x",
        "%foo:bar",
        "~~/A",
        "/A~/B",
        "/A.b.c",
        "/A/B.c/D",
        "/A//B/.c",
        ".A",
        "./A",
        "   ",
        "(/A",
        "/A{isa:Mesh",
        "/A[a-z",
        "/A -",
        "%Sub:foo",
    ] {
        assert!(PathExpression::parse(input).is_err(), "{input:?} parses");
    }
}

/// A relative pattern after `~`, `(` or an operator stays relative: each
/// pattern is written as if alone, as `SdfPathPattern::GetText` writes it
/// into its own string. Each pair was checked against OpenUSD 26.11.
#[test]
fn relative_patterns_stay_relative_in_text() {
    for (input, written) in [
        ("~*", "~*"),
        ("/A + *", "/A + *"),
        ("/A *", "/A *"),
        ("~..", "~.."),
        ("~.", "~."),
        ("~.//", "~.//"),
        ("~{x}", "~{x}"),
        ("~*.a", "~*.a"),
        ("/A - B/C", "/A - B/C"),
        ("(/A) & B/C", "/A & B/C"),
        ("~(* + A)", "~(* + A)"),
        ("~A//B", "~A//B"),
        ("//A + .//B", "//A + .//B"),
    ] {
        let expression = pattern(input);
        assert_eq!(expression.text(), written, "{input}");
        assert_eq!(expression.lossless_text(), written, "{input}");
        assert_eq!(PathExpression::parse(written), Ok(expression), "{input}");
    }
}

/// Combining expressions simplifies them as `SdfPathExpression::MakeOp`
/// does, and `%_` splices in the weaker expression.
#[test]
fn composition_simplifies_as_openusd_does() {
    let parse = |t: &str| PathExpression::parse(t).expect(t);
    let compose = |strong: &str, weak: &str| parse(strong).compose_over(&parse(weak)).text();
    assert_eq!(compose("/A %_", "/B /C"), "/A (/B /C)");
    assert_eq!(compose("/A - %_", "/B - /C"), "/A - (/B - /C)");
    assert_eq!(compose("~%_", ""), "//");
    assert_eq!(compose("%_ - %_", ""), "");
    assert_eq!(compose("// - %_", "/A"), "~/A");
    assert!(parse("%/A:b /C").contains_references());
    assert!(!parse("/A /B").contains_references());
    assert!(parse("%_ /C").contains_weaker_reference());
    assert!(!parse("A /B").is_absolute());
    assert!(parse("/A %:x").is_absolute() && !parse("/A %:x").is_complete());
    assert_eq!(
        parse("A ../B %../X:y")
            .make_absolute(&["P".into(), "Q".into()])
            .text(),
        "/P/Q/A /P/B %/P/X:y"
    );
}

/// A resolver over a table of named expressions on one prim.
struct Table(Vec<(&'static str, &'static str)>);

impl ReferenceResolver for Table {
    type Key = String;

    fn resolve(
        &mut self,
        _from: &String,
        reference: &ExpressionReference,
    ) -> Option<(String, PathExpression)> {
        let (name, text) = self.0.iter().find(|(name, _)| *name == reference.name())?;
        Some((String::from(*name), PathExpression::parse(text).ok()?))
    }
}

/// References resolve recursively; a cycle and a missing name resolve to
/// nothing, and the same expression may be reached twice along different
/// branches.
#[test]
fn references_resolve_with_cycles_as_nothing() {
    let mut table = Table(Vec::from([
        ("top", "/T %:mid %:mid2"),
        ("mid", "/M %:leaf %:top"),
        ("mid2", "%:leaf - /Z"),
        ("leaf", "/L %:gone %_"),
    ]));
    let top = PathExpression::parse("/T %:mid %:mid2").unwrap();
    let resolved = top.resolve_complete(String::from("top"), &mut table);
    assert_eq!(resolved.expression.text(), "/T (/M /L) (/L - /Z)");
    assert_eq!(resolved.referenced, ["mid", "leaf", "mid2"]);
    assert_eq!(
        resolved.problems,
        [
            ReferenceProblem::Missing {
                from: String::from("leaf"),
                reference: PathExpression::parse("%:gone")
                    .unwrap()
                    .references()
                    .next()
                    .unwrap()
                    .clone(),
            },
            ReferenceProblem::Cycle {
                from: String::from("mid"),
                reference: PathExpression::parse("%:top")
                    .unwrap()
                    .references()
                    .next()
                    .unwrap()
                    .clone(),
                target: String::from("top"),
            },
            ReferenceProblem::Missing {
                from: String::from("leaf"),
                reference: PathExpression::parse("%:gone")
                    .unwrap()
                    .references()
                    .next()
                    .unwrap()
                    .clone(),
            },
        ]
    );
}

/// Predicates for the matching tests: `even` holds for names of even
/// length, `named:x` for the name `x`, and `open` for paths with no element
/// named `Stop`, constantly so below one.
struct Toy<'s>(&'s InMemoryStore);

#[derive(Clone, Debug, PartialEq)]
enum ToyCall {
    Even,
    Open,
    Named(String),
}

impl Predicates for Toy<'_> {
    type Call = ToyCall;

    fn bind(&self, call: &PredicateCall) -> Result<ToyCall, PredicateBindError> {
        match (call.name.as_str(), call.positional().next()) {
            ("even", None) => Ok(ToyCall::Even),
            ("open", None) => Ok(ToyCall::Open),
            ("named", Some(ArgValue::String(name))) => Ok(ToyCall::Named(name.clone())),
            _ => Err(PredicateBindError::unknown(&call.name)),
        }
    }

    fn evaluate(&self, call: &ToyCall, object: TargetPath) -> MatchResult {
        let tokens = &self.0.tokens;
        let (prim, property) = match object {
            TargetPath::Prim(prim) => (prim, None),
            TargetPath::Property(p) => (p.prim_path(), Some(tokens.resolve(p.property()))),
        };
        let segments = self.0.paths.resolve(prim).segments();
        let name = property
            .or_else(|| segments.last().map(|t| tokens.resolve(*t)))
            .unwrap_or("");
        match call {
            ToyCall::Even => MatchResult::varying(name.len() % 2 == 0),
            ToyCall::Open if segments.iter().any(|t| tokens.resolve(*t) == "Stop") => {
                MatchResult::constant(false)
            }
            ToyCall::Open => MatchResult::varying(true),
            ToyCall::Named(wanted) => MatchResult::varying(name == wanted),
        }
    }
}

fn paths(store: &mut InMemoryStore) -> Vec<TargetPath> {
    let mut out = Vec::new();
    for text in [
        "/World",
        "/World/Rocks",
        "/World/Rocks/Pebble",
        "/World/Rocks/Pebble/Chip",
        "/World/Rocks/Stop",
        "/World/Rocks/Stop/Deep",
        "/World/Sky",
        "/World/Sky/Cloud",
        "/Other",
        "/Other/Rocks",
    ] {
        let prim = store.path(text);
        out.push(TargetPath::Prim(prim));
        for name in ["size", "points:x"] {
            let name = store.tokens.intern(name);
            out.push(TargetPath::Property(PropertyPath::new(prim, name)));
        }
    }
    out
}

/// Matches computed by hand from `SdfPathExpressionEval::_Match`'s rules,
/// and the same results incrementally: whenever the incremental search
/// says a result is constant, every descendant has it.
#[test]
fn matching_and_searching_agree() {
    let mut store = InMemoryStore::default();
    let all = paths(&mut store);
    let display =
        |path: TargetPath, store: &InMemoryStore| path.display(&store.paths, &store.tokens);
    for (expression, expected) in [
        ("/World", &["/World"][..]),
        ("/World/*", &["/World/Rocks", "/World/Sky"][..]),
        (
            "/World//",
            &[
                "/World",
                "/World.size",
                "/World.points:x",
                "/World/Rocks",
                "/World/Rocks.size",
                "/World/Rocks.points:x",
                "/World/Rocks/Pebble",
                "/World/Rocks/Pebble.size",
                "/World/Rocks/Pebble.points:x",
                "/World/Rocks/Pebble/Chip",
                "/World/Rocks/Pebble/Chip.size",
                "/World/Rocks/Pebble/Chip.points:x",
                "/World/Rocks/Stop",
                "/World/Rocks/Stop.size",
                "/World/Rocks/Stop.points:x",
                "/World/Rocks/Stop/Deep",
                "/World/Rocks/Stop/Deep.size",
                "/World/Rocks/Stop/Deep.points:x",
                "/World/Sky",
                "/World/Sky.size",
                "/World/Sky.points:x",
                "/World/Sky/Cloud",
                "/World/Sky/Cloud.size",
                "/World/Sky/Cloud.points:x",
            ][..],
        ),
        ("//Rocks", &["/World/Rocks", "/Other/Rocks"][..]),
        ("//Rocks//Ch?p", &["/World/Rocks/Pebble/Chip"][..]),
        (
            "/World//*.size - //Rocks//",
            &["/World/Sky.size", "/World/Sky/Cloud.size"][..],
        ),
        (
            "//*.points:*",
            &[
                "/World.points:x",
                "/World/Rocks.points:x",
                "/World/Rocks/Pebble.points:x",
                "/World/Rocks/Pebble/Chip.points:x",
                "/World/Rocks/Stop.points:x",
                "/World/Rocks/Stop/Deep.points:x",
                "/World/Sky.points:x",
                "/World/Sky/Cloud.points:x",
                "/Other.points:x",
                "/Other/Rocks.points:x",
            ][..],
        ),
        (
            "/World/Rocks/*{even}",
            &["/World/Rocks/Pebble", "/World/Rocks/Stop"][..],
        ),
        (
            "/World//{open}",
            &[
                "/World",
                "/World.size",
                "/World.points:x",
                "/World/Rocks",
                "/World/Rocks.size",
                "/World/Rocks.points:x",
                "/World/Rocks/Pebble",
                "/World/Rocks/Pebble.size",
                "/World/Rocks/Pebble.points:x",
                "/World/Rocks/Pebble/Chip",
                "/World/Rocks/Pebble/Chip.size",
                "/World/Rocks/Pebble/Chip.points:x",
                "/World/Sky",
                "/World/Sky.size",
                "/World/Sky.points:x",
                "/World/Sky/Cloud",
                "/World/Sky/Cloud.size",
                "/World/Sky/Cloud.points:x",
            ][..],
        ),
        (
            "/World/Rocks/*{named:Stop}//",
            &[
                "/World/Rocks/Stop",
                "/World/Rocks/Stop.size",
                "/World/Rocks/Stop.points:x",
                "/World/Rocks/Stop/Deep",
                "/World/Rocks/Stop/Deep.size",
                "/World/Rocks/Stop/Deep.points:x",
            ][..],
        ),
        (
            "~//Rocks// & /Other//",
            &["/Other", "/Other.size", "/Other.points:x"][..],
        ),
        (
            "/World/Rocks.size /Other.points:x",
            &["/World/Rocks.size", "/Other.points:x"][..],
        ),
        ("", &[][..]),
    ] {
        let parsed = PathExpression::parse(expression).expect(expression);
        let toy = Toy(&store);
        let matcher = parsed.matcher(&toy).expect(expression);
        let mut searcher = matcher.searcher();
        let mut got = Vec::new();
        let mut constants: Vec<(TargetPath, bool)> = Vec::new();
        for path in &all {
            let result = matcher.matches(&toy, &store, *path);
            let incremental = searcher.next(&toy, &store, *path);
            assert_eq!(
                result.value,
                incremental.value,
                "{expression}: {} matched and searched differently",
                display(*path, &store)
            );
            if result.value {
                got.push(display(*path, &store));
            }
            for (ancestor, value) in &constants {
                if is_descendant(&store, *path, *ancestor) {
                    assert_eq!(
                        result.value,
                        *value,
                        "{expression}: {} breaks a constant",
                        display(*path, &store)
                    );
                }
            }
            if result.is_constant() {
                constants.push((*path, result.value));
            }
        }
        let mut expected: Vec<String> = expected.iter().map(|s| String::from(*s)).collect();
        expected.sort();
        got.sort();
        assert_eq!(got, expected, "{expression}");
    }
}

fn is_descendant(store: &InMemoryStore, path: TargetPath, ancestor: TargetPath) -> bool {
    let TargetPath::Prim(ancestor) = ancestor else {
        return false;
    };
    let prim = match path {
        TargetPath::Prim(prim) if prim == ancestor => return false,
        TargetPath::Prim(prim) => prim,
        TargetPath::Property(p) => p.prim_path(),
    };
    store
        .paths
        .resolve(ancestor)
        .is_prefix_of(store.paths.resolve(prim))
}

/// Linking fails as `SdfMakePathExpressionEval` does: on references,
/// relative prefixes, unbound predicates and malformed globs.
#[test]
fn linking_reports_why_it_fails() {
    let store = InMemoryStore::default();
    let toy = Toy(&store);
    let link = |t: &str| PathExpression::parse(t).unwrap().matcher(&toy).err();
    assert!(matches!(
        link("/A %:b"),
        Some(MatcherError::Incomplete { .. })
    ));
    assert!(matches!(link("A"), Some(MatcherError::Incomplete { .. })));
    assert!(matches!(
        link("//{odd}"),
        Some(MatcherError::Predicate {
            error: PredicateBindError::Unknown { .. },
            ..
        })
    ));
    assert!(matches!(link("/A[!]"), Some(MatcherError::Glob { .. })));
    assert_eq!(link("//{even} /B"), None);
    assert!(PathExpression::nothing().matcher(&toy).unwrap().is_empty());

    // A final segment that starts with a bare predicate, matched against
    // the pattern's prefix itself, is too short to match; OpenUSD 26.11
    // reads before its path's first element there (undefined behavior).
    let store = InMemoryStore::default();
    let world = store.path("/World");
    let toy = Toy(&store);
    let matcher = PathExpression::parse("/World//{even}/*")
        .unwrap()
        .matcher(&toy)
        .unwrap();
    assert_eq!(
        matcher.matches(&toy, &store, TargetPath::Prim(world)),
        MatchResult::varying(false)
    );
    let _ = format!("{}", link("//{odd}").unwrap());
}

/// Levels of nesting, and operands in a chain, for the stack-safety
/// tests: far past what recursing once per level fits in
/// [`on_small_stack`]'s stack.
const DEEP: usize = 100_000;

/// Runs `test` on a 256 KiB stack, which recursing once per level of a
/// [`DEEP`] expression would overflow. WASI runs tests without threads, so
/// there it runs on the test's own stack.
fn on_small_stack(test: impl FnOnce() + Send + 'static) {
    #[cfg(not(target_os = "wasi"))]
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(test)
        .expect("a test thread")
        .join()
        .expect("the test passes");
    #[cfg(target_os = "wasi")]
    test();
}

fn pattern(text: &str) -> PathExpression {
    PathExpression::parse(text).expect(text)
}

/// Sets the predicate of component `index` of `expression`, one pattern.
fn set_predicate(expression: &mut PathExpression, index: usize, predicate: PredicateExpression) {
    let Some(ExpressionNode::Pattern(pattern)) = expression.nodes.front_mut() else {
        panic!("{expression:?} is not a pattern");
    };
    pattern.components[index].predicate = Some(predicate);
}

/// `/A0 + (/A1 + (... + /An))`: each operand on the left of the rest, as
/// building an expression from the end does.
fn right_nested(n: usize) -> PathExpression {
    let mut expression = pattern(&format!("/A{n}"));
    for i in (0..n).rev() {
        expression = PathExpression::op(SetOp::Union, pattern(&format!("/A{i}")), expression);
    }
    expression
}

/// Expressions built by the constructors at any depth and length clone,
/// compare, write, link, match and drop without recursing.
#[test]
fn constructed_expressions_are_stack_safe() {
    on_small_stack(|| {
        let right = right_nested(DEEP);
        let mut left = pattern("/A0");
        for i in 1..=DEEP {
            left = PathExpression::op(SetOp::Union, left, pattern(&format!("/A{i}")));
        }
        // `~(/A0 & ~(/A1 & ~(...)))`: complements between the levels.
        let mut complements = pattern("/B");
        for _ in 0..DEEP {
            complements = PathExpression::complement(PathExpression::op(
                SetOp::Intersection,
                pattern("/A0"),
                complements,
            ));
        }
        assert_eq!(right.clone(), right);
        assert_ne!(right, left);
        assert_eq!(right.patterns().count(), DEEP + 1);
        let text = right.text();
        assert!(text.starts_with("/A0 + (/A1 + (/A2"), "{}", &text[..40]);
        assert!(text.ends_with(&format!("/A{DEEP}{}", ")".repeat(DEEP - 1))));
        assert_eq!(right.lossless_text(), text);
        assert!(left.text().ends_with(&format!(" + /A{DEEP}")));
        assert!(complements.text().starts_with("~(/A0 & ~(/A0 & ~("));

        let store = InMemoryStore::default();
        let toy = Toy(&store);
        let paths = [
            TargetPath::Prim(store.path("/A7")),
            TargetPath::Prim(store.path(&format!("/A{DEEP}"))),
            TargetPath::Prim(store.path("/B")),
            TargetPath::Prim(store.path("/C")),
        ];
        for (expression, expected) in [
            (&right, [true, true, false, false]),
            (&left, [true, true, false, false]),
            // An even number of complements: `/A0 & ~(/A0 & ...)` is
            // nothing, so the outermost complement is everything.
            (&complements, [true, true, true, true]),
        ] {
            let matcher = expression.matcher(&toy).expect("complete");
            let mut searcher = matcher.searcher();
            for (path, expected) in paths.iter().zip(expected) {
                assert_eq!(matcher.matches(&toy, &store, *path).value, expected);
                assert_eq!(searcher.next(&toy, &store, *path).value, expected);
            }
        }
    });
}

/// Substituting references builds nesting as deep as the chain of
/// expressions it splices in, without recursing; resolving a chain of
/// named references does not recurse either.
#[test]
fn substitution_is_stack_safe() {
    on_small_stack(|| {
        // `/A0 + %_` over `/A1 + %_` over ... : the right-nested union.
        let mut composed = PathExpression::weaker();
        for i in (0..=DEEP).rev() {
            let strong = pattern(&format!("/A{i} + %_"));
            composed = strong.resolve_references(&mut |_| core::mem::take(&mut composed));
        }
        let composed = composed.compose_over(&PathExpression::nothing());
        assert_eq!(composed, right_nested(DEEP));
        assert!(!composed.compose_over(&pattern("/B")).contains_references());

        /// `%:c<i>` names `/P<i> + %:c<i+1>`, to `c<DEEP>`.
        struct Chain;
        impl ReferenceResolver for Chain {
            type Key = usize;
            fn resolve(
                &mut self,
                _: &usize,
                reference: &ExpressionReference,
            ) -> Option<(usize, PathExpression)> {
                let i: usize = reference.name().strip_prefix('c')?.parse().ok()?;
                let next = if i < DEEP {
                    format!("/P{i} + %:c{}", i + 1)
                } else {
                    format!("/P{i}")
                };
                Some((i, PathExpression::parse(&next).ok()?))
            }
        }
        let resolved = pattern("%:c0").resolve_complete(usize::MAX, &mut Chain);
        assert!(resolved.problems.is_empty());
        assert_eq!(resolved.referenced.len(), DEEP + 1);
        assert!(resolved.expression.is_complete());
        assert_eq!(resolved.expression.patterns().count(), DEEP + 1);
        assert!(resolved.expression.text().starts_with("/P0 + (/P1 + (/P2"));
    });
}

/// Predicate expressions built at any depth write, link and run without
/// recursing.
#[test]
fn constructed_predicates_are_stack_safe() {
    on_small_stack(|| {
        let even = || {
            PredicateExpression::call(PredicateCall {
                kind: CallKind::Bare,
                name: "even".into(),
                args: Vec::new(),
            })
        };
        // `not (even and not (even and ...))`, and a long `or` chain.
        let mut nested = even();
        for _ in 0..DEEP {
            nested = !PredicateExpression::op(PredicateOp::And, even(), nested);
        }
        let mut chain = even();
        for _ in 0..DEEP {
            chain = PredicateExpression::op(PredicateOp::Or, chain, !even());
        }
        assert!(nested.text().starts_with("not (even and not (even and"));
        assert!(chain.text().ends_with(" or not even"));
        assert_eq!(chain.calls().count(), DEEP + 1);
        assert_eq!(nested.clone(), nested);

        let store = InMemoryStore::default();
        let toy = Toy(&store);
        // On an even name, each level of `nested` negates the one inside;
        // on an odd one, `not (even and ...)` holds.
        let parity = DEEP.is_multiple_of(2);
        for (predicate, on_even, on_odd) in [(nested, parity, true), (chain, true, true)] {
            let mut expression = pattern("/*{even}");
            set_predicate(&mut expression, 0, predicate);
            let matcher = expression.matcher(&toy).expect("linked");
            for (path, expected) in [("/AB", on_even), ("/ABC", on_odd)] {
                let path = TargetPath::Prim(store.path(path));
                assert_eq!(
                    matcher.matches(&toy, &store, path).value,
                    expected,
                    "{path:?}"
                );
            }
        }
    });
}

/// Text nested or chained to any depth parses, as it does in OpenUSD
/// 26.11, whose grammar has no nesting limit, and what it writes parses
/// back to the same expression.
#[test]
fn deep_text_parses_and_round_trips() {
    on_small_stack(|| {
        let n = DEEP;
        let nested = |open: &str, inner: &str, close: &str| {
            format!("{}{inner}{}", open.repeat(n), close.repeat(n))
        };
        for (text, written) in [
            (nested("(", "/A", ")"), Some(String::from("/A"))),
            (nested("(/A ", "/B", ")"), None),
            (nested("/A - (", "/B", ")"), None),
            (nested("~(/A & ", "/B", ")"), None),
            (
                format!("//{{{}}}", nested("(", "x", ")")),
                Some(String::from("//{x}")),
            ),
            (format!("//{{{}x}}", "not ".repeat(n)), None),
            (format!("//{{{}}}", nested("not (", "x", ")")), None),
            (format!("//{{{}}}", nested("(x and ", "x", ")")), None),
            (alloc::vec!["/A"; n].join(" + "), None),
            (alloc::vec!["/A"; n].join(" "), None),
            (format!("//{{{}}}", alloc::vec!["x"; n].join(" and ")), None),
            (format!("//{{{}}}", alloc::vec!["x"; n].join(" ")), None),
        ] {
            let parsed = PathExpression::parse(&text)
                .unwrap_or_else(|error| panic!("{}...: {error}", &text[..20]));
            if let Some(written) = written {
                assert_eq!(parsed.text(), written);
            }
            for written in [parsed.text(), parsed.lossless_text()] {
                assert_eq!(
                    PathExpression::parse(&written).as_ref(),
                    Ok(&parsed),
                    "{}...",
                    &text[..20]
                );
            }
        }
        // `// - X` simplifies to `~X`, one level deeper than its text:
        // still text the parser reads, as composition stores it.
        let deep = nested("(/A - ", "/B", ")");
        for expression in [
            pattern(&format!("// - {deep}")),
            pattern("// - %_").compose_over(&pattern(&deep)),
        ] {
            let text = expression.lossless_text();
            assert!(text.starts_with("~(/A - (/A - "));
            assert_eq!(PathExpression::parse(&text), Ok(expression));
        }
        // Groups left open fail at the end of the text, as in OpenUSD.
        let unclosed = format!("{}/A", "(".repeat(n));
        assert_eq!(
            PathExpression::parse(&unclosed).map_err(|error| error.offset),
            Err(unclosed.len())
        );
    });
}
