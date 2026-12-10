# Layerstack CLI

Install with Rust 1.89 or later. The executable is named `layerstack`. From a checkout, use `cargo install --path layerstack_cli` in place of the former `--path layerstack_io`.

## Print, convert and flatten layers

```sh
layerstack cat scene.usdz
layerstack cat --out scene.usdc scene.usda
layerstack cat --flatten --out baked.usdc scene.usda
layerstack cat --flatten-layer-stack --out consolidated.usda scene.usda
```

In its default mode, `cat` reads a single layer without composing external
dependencies. A USDZ input selects its default layer. Use the explicit
`archive.usdz[member.usda]` form to select a member. Output is USDA on stdout
or USDA/USDC in a file. The file extension selects the format unless
`--format usda` or `--format usdc` overrides it.

`--flatten` composes the stage and prepares its clip inputs before baking
composed opinions. `--flatten-layer-stack` consolidates recursive sublayers
while keeping references, payloads, and variants authored. Missing sublayers
fail the operation. External reference and payload layers are outside the
sublayer merge and retain their authored arcs.

## Browse and summarize a composed hierarchy

```sh
layerstack tree --depth 2 --properties scene.usda /World
layerstack stats --unloaded --json scene.usdz
```

`tree` displays the stage or one selected subtree. Depth zero shows the
starting prim. Use `--metadata` for authored stage and prim information,
`--properties` for attributes and relationships, and `--simple` for names.
The JSON tree carries full paths, payload state, and optional property names.

`stats` counts opened layers and the populated prim namespace, excluding the
pseudo-root and including inactive roots. It reports instance roots, instance
proxy descendants, shared prototypes, prototype descendants, and counts by
prim type. Untyped prims use an empty type key in JSON. The JSON counts are
numbers. Both commands retain USDC arrays without reading geometry values.
Use `--unloaded` to open with payloads excluded. Stats report that policy
alongside their counts.

## Localize or list a USDZ package

```sh
layerstack zip --dry-run --json scene.usda
layerstack zip --out scene.usdz scene.usda
layerstack zip --list scene.usdz
```

Package creation follows authored asset uses across variants, names the root
member `scene.usda`, and localizes the dependency layers and resources into
the archive. The report shows member names, original and rewritten asset
spellings, and unresolved uses. A dry run prepares the same candidate and can
read its resources. It writes no files. An incomplete dependency inventory
returns status 1 and prevents publication. Usage and I/O failures return 2.

`--list` reads the outer directory by ranges. Its report labels verification
as `directoryOnly` because the command reads no member bodies.

## Stitch layers and author value clips

```sh
layerstack stitch --out merged.usda strong.usda weak.usda
layerstack stitch-clips --clip-path /Model --out motion clip01.usda clip02.usda
layerstack explain --time 12 motion/scene.usda /Model.height
```

`stitch` merges authored layers in strongest-first order. It unions time
samples, keeping the stronger value at duplicate times. The report identifies
approximated list operations and conflicting time metadata that kept the
stronger value.

`stitch-clips` takes an explicit sequence and uses each input's authored
time bounds. It creates a new directory containing `scene.usda`,
`topology.usda`, and `manifest.usda`. The root points back to the original
clip assets, using paths relative to the bundle where possible. Use
`--clip-set NAME` to choose a set name. Both commands support JSON reports.

## Compare authored layers

Install the command from a workspace checkout and compare two files.

```sh
cargo install --path layerstack_cli --bin layerstack
layerstack diff before.usda after.usdc
layerstack diff --json before.usdc after.usdc
layerstack diff --stat before.usda after.usda
layerstack diff --path /World/Mesh before.usda after.usda
```

The command compares each layer's own opinions, including variant branches,
relationship target edits, connections and authored time samples. A sublayer
or reference is compared by its authored asset path. Changing the contents of that external file alone
leaves the referring layer equal.

For example, editing two point positions in a mesh produces one line.

```text
changed /Mesh.points default: 2 of 8192 elements changed at indices [17, 804]
```

Exit status is `0` for equal authored content, `1` for differences, or `2`
when the comparison could not be completed.

With `--stat`, the command prints one line with counts of added, removed and
changed records and distinct paths. A single path can have several field or
sample changes. Use `--stat --json` for the counts as numbers. Full detail and
summary use the same comparison and exit codes in both modes. The summary counts
records as it compares and skips value previews. Use `layerstack diff --quiet
BEFORE AFTER` in scripts that only need the exit status. It validates both
inputs, stops comparing at the first difference and writes diagnostics to stderr
if the comparison fails.

Use `--path /World/Mesh` to compare that prim, its properties and descendants.
Authored comparison includes matching prims inside every variant, even when a
variant is on an ancestor. Composed comparison uses the stage namespace. Both
inputs still undergo complete validation. A subtree absent on both sides compares
equal. The JSON report records the requested path in `scope`.

By default, the CLI can decode the two authored layers concurrently when each
input is at least 256 KiB. Pass `--jobs 1` to reduce peak memory by decoding
one layer at a time. Byte-identical files still go through validation once.

JSON output contains an `equal` boolean and a `changes` array. Each change
identifies its spec path, change kind and field (or a whole spec). Array edits
include the before and after lengths, the total count of differing positions and
the first eight differing indices. Rust callers can compare two byte slices
through `layerstack_io::diff::diff_layers`. For repeated comparisons,
`layerstack_io::diff::ComparableLayer::read` prepares each input once and
supports detailed changes, counts, or an equality check. Values in the report are bounded
previews. The comparison uses the full values.

## Compare composed stages

Use `--composed` when a change in a sublayer, reference, payload or selected
variant might affect the stage. Both roots open with the filesystem resolver.
For example, two copies of a root can contain identical references to
`./model.usda` while the models beside them have different animation.

```sh
layerstack diff --composed before/scene.usda after/scene.usda
layerstack explain --time 10 after/scene.usda /Assembly.size
```

The comparison takes a lossless flattened snapshot in memory of each stage,
expands instances to their stage paths and anchors asset-valued fields to their
source layers. It compares the resulting fields, target lists, defaults and
animation in stage time. External resource contents such as texture pixels are
outside the comparison. As with `explain`, the CLI uses authored declarations
and active variant selections. A changed sample identifies both the property
and the frame to query. Explain a removal against the before stage.

The exit codes and change records match the authored diff. Composed JSON
adds `"mode":"composed"`. When a dependency cannot be read or a stage cannot
be flattened losslessly, the command exits with status `2`. The JSON error
identifies the input side, stage, code and reason.

## Explain a composed property

Take a property path from a diff and query it against the root of the stage
that uses the layer. The source layer and authored spec path identify where to
make an edit, including when a reference maps a prim to a different path.

```sh
layerstack explain scene.usda /Model.weight
layerstack explain --time 5 scene.usda /Model.animated
layerstack explain --json scene.usda /Model.parts
```

An attribute report shows its resolved value and the roles of the consulted
opinions, strongest first. Authored connections appear separately. A relationship
report shows the final target paths and each layer's authored list edits.
Arrays and dictionaries have count previews. Numeric queries use stage time.
The command composes the stage's active variants and uses authored declarations.
Schema-only properties and schema fallback values require a registry and are
outside this command's scope.

A completed query exits with status `0`, including when an authored block
leaves a property without a value. An invalid query, missing property or
incomplete stage exits with status `2`. With `--json`, query results contain
`stage`, `property`, `time` and `fields`. A stage or lookup failure produces an
`error` object with a code and message.

## Trace a material

```sh
layerstack material scene.usda /World/Mesh
layerstack material --json --purpose preview --context mtlx scene.usda /World/Mesh
```

The command uses the USD and USD Shade schemas to resolve direct, inherited and
collection bindings. It reports the winning relationship, material target,
surface shader and each connection on the terminal path. The winning
relationship is a property path you can query with `explain`. Repeat
`--context` to try render contexts in order. An unbound prim yields an
`unbound` record. A broken target or cycle has its own diagnostic record.

## Find asset dependencies

```sh
layerstack deps scene.usda
layerstack deps --json scene.usdz
layerstack deps --asset ./model.usda --spec /World/Model scene.usda
```

Each record names the authored asset, role, source layer and spec. A field is
included where the layer assigns one. Discovery visits all variant branches in
the layers it can load. Loaded layers report their identifiers. Local resources
are checked for existence and a UDIM pattern produces one row per tile.
Missing files stay in the report so you can locate the broken opinion.
Identity metadata is labeled separately. Resolver expressions, clip templates
and opaque package resources can have `unchecked` status. Exit status 0 means
the inventory ran, including when it found missing uses.
Use `--asset`, `--layer`, `--spec`, or `--field` to narrow to exact authored
uses. A filtered result includes the identifier anchored to the authoring
layer when known. A filter with no matching use returns status 2.

## Browse scene paths

```sh
layerstack inspect scene.usda
layerstack inspect --json scene.usda /World
layerstack inspect --limit 100 scene.usda /World/Mesh
```

Start at the root to see its default prim and children, then pass a child path
to inspect that prim. Each listing includes the total direct children and
authored properties. Up to 25 of each are shown by default. Use a property
path with `explain` to query its value or targets.

## Check a stage

```sh
layerstack check scene.usda
layerstack check scene.usda --json
layerstack check --time 1 --time 12.5 scene.usda
layerstack check --list-rules --json
layerstack check --rule DefaultPrim --rule AttributeTypes scene.usda
layerstack check --keyword UsdPhysicsValidators --prim /World --subtree --json scene.usda
layerstack check --rule usdUtilsValidators:RootPackageValidator scene.usdz
layerstack check --rule ShaderSdrCompliance --shader-defs studio.mtlx scene.usda
```

The check reports missing assets, composition errors and inconsistent mesh face
counts or vertex indices. Asset discovery uses the same filesystem and UDIM
checks as `deps` and visits all authored variant branches in the layers it can
load. Resolver expressions, clip templates and opaque package resources can
yield `unchecked` records. Asset existence checks leave contents such as
texture pixels unread.

Without a rule selection, the command runs `Assets`, `CompositionErrors`,
and `MeshTopology`. Use `--all` for the full catalog, including package,
physics, authorship, shade, light and skeleton validators. Repeat `--rule`
with a short name or a full validator identifier. Repeat `--keyword` to
include matching rules. `--list-rules` shows identifiers, keywords, schema
types, time domains and fixers. It can also take rule and keyword filters.

Use `--prim PATH` to check one composed prim, or add `--subtree` for its
descendants. A scoped default or `--all` run selects prim validators.
Explicitly selected stage or package validators require stage scope. Package
validators gather their own file evidence and can report invalid USDZ
package layouts through recovery import.

`ShaderSdrCompliance` uses stock OpenUSD and bundled MaterialX shader nodes.
Repeat `--shader-defs FILE` to add USD shader definitions or MaterialX
nodedefs, including source-asset requests that resolve to those files. Shader
source requests that cannot be resolved against the registry remain findings.

For a finding that lists an applicable fixer, preview the edit by naming
the rule, fixer and exact prim. Add `--in-place` to recheck the result and
save the root layer.

```sh
layerstack check --rule MaterialBindingApi --prim /World/Mesh \
  --fix ApplyMaterialBindingAPI scene.usda
```

Mesh validation follows the validator framework’s traversal of active, loaded,
defined prims, including instance proxies. With no `--time`,
it checks USD default time. Repeat `--time N` for specific finite stage time
codes. Numeric requests use standard USD time resolution, including interpolation,
arc time offsets and value clips. The check evaluates each distinct requested time
once per mesh. It does not scan the timeline between requested times.

A topology finding gives the failing stage time, composed prim path and strongest
contributing authored site for each implicated input when available. An authored
block can also be the source. For clip values, the source fields name the
bracketing clip sites when available. If clip inputs cannot be resolved, the check
reports the composed property and skips topology validation for that mesh at that time.

Exit status is `0` when the checks ran and found no errors, even if some
asset uses were unchecked. Status `1` means the check found errors or `--strict` was used and the check found warnings. Status
`2` means the invocation was invalid or the check was incomplete, for
example because a layer failed to parse.

JSON output uses the `records` array shared with `deps`. Its first record
has kind `check` and gives coverage and counts. `meshTime` is `default`
for the default invocation. Numeric requests use `meshTimes`, a comma-separated
list of distinct stage time codes in ascending order. If clip resolution skips
mesh evaluations, `meshFullyEvaluatedTimes` lists the times checked for every mesh. Findings carry a `status`
of `missing`, `error`, `failed` (incomplete), or `unchecked`. Asset findings
have the same kinds and authored fields as `deps` where available; a load
failure no authored field accounts for, or a missing package member, has kind
`assetLoad` (with `layer`, `asset` or `member`, `status` and `message`).
Composition and topology findings have kinds `composition` and `meshTopology`.
Validator findings include a validator identifier, problem code, compound
identifier, severity and any applicable fixers. A finding with multiple sites
has a report-local `finding` key. Its `relatedSite` records reuse that key and
include the site index and available paths. `validationFailure` records
describe validators that could not finish. The summary reports selected rules,
warning counts and actual validator invocations.
An invocation or stage-open failure produces an `error` object with a code
and message.

## Smooth mesh normals

Select meshes by composed prim path. Repeat `--prim` to update several meshes
in one edit.

```sh
layerstack optimize normals --prim /World/Mesh --sharp-angle 60 --dry-run scene.usda
layerstack optimize normals --prim /World/Mesh --out normals.usda scene.usda
```

Use `--dry-run` to calculate normals and report work without writing. Use
`--out` with an unused path to create an override layer, then open it as the
session layer over the original stage. An existing output is refused with
`output_exists`, so a second optimization preserves the first output. The
override can also address referenced meshes. The command reopens the stage
with the saved override and checks the composed normals.

Polygonal meshes must have `subdivisionScheme = "none"` and static geometry
and normals. The generated `primvars:normals` replaces effective normals with
one value per face corner. Edges above `--sharp-angle` (default 60 degrees)
are hard. Choose `--weighting angle`, `area` or `angle-area` (default).
The report gives point, face and corner counts and phase timings. Use `--json`
for scriptable results and errors. A refused edit exits with status 2.

## Compute mesh extents

```sh
layerstack optimize compute-extents --prim /World/Mesh --dry-run scene.usda
layerstack optimize compute-extents --prim /World/Mesh --out extents.usdc scene.usda
```

Compute the minimum and maximum local-space corners from each selected mesh's
composed points. Repeat `--prim` for multiple meshes. The operation replaces
stale `extent` opinions and supports both polygonal and subdivision meshes.
It requires finite, nonempty points on leaf meshes with static points and
extents. Bounds consumers may skip child geometry when a prim has an authored
extent, so a mesh with children is refused.

A dry run reports the corners. Choose a new path for the override, which
contains the extent opinions and can be opened as a session layer over the
original stage. Layerstack reopens the stage with that override to verify the
saved bounds.

## Count mesh vertices

```sh
layerstack optimize count-vertices --min-vertices 100000 --json scene.usda
layerstack optimize count-vertices --root /World/Props --time 24 scene.usda
```

Report the length of each composed mesh's `points` array, ordered from
largest to smallest. Counts include unused points and each native instance
occurrence. Stage totals cover the selected subtree before the threshold
filter. Without `--time` the command reads USD default values. A mesh without
a points value at the requested time contributes zero. Both commands support
`--json` for report records and errors.
