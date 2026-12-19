# Summary

The graph compiler selects a node's implementation from the types that arrive at its inputs.
Where a wire's type does not match any implementation, it inserts adapter nodes on that input, choosing the cheapest plan by a fixed cost order.
Adapters are ordinary nodes that declare themselves with `#[node_macro::node(adapter(conversion))]` or `adapter(rank)`.

# Motivation

The legacy pipeline decides conversions before it knows any types.
The preprocessor wraps every input that might need a conversion in an `IntoNode` or `ConvertNode`, keyed by the destination type alone, so the wrapper cannot depend on the type that actually arrives.
This causes four problems:

- Every adaptable input pays for a wrapper node at runtime, even when the types already match.
- The extra input a converter needs (such as `&WgpuExecutor`) is chosen by looking at the first registered implementation, which forces all implementations of one destination to share it.
- Inputs that accept several types get no conversion at all.
- Whether a type can be converted to is encoded by the registry's shape, such as whether an identity `IntoNode` is registered.

All four go away if implementations are selected after the input types are known.
Adapters then appear only where a wire needs one, each is chosen for the type it receives, and a node declares itself an adapter instead of relying on the registry's shape.

# Guide-level explanation

This section describes type resolution from the perspective of a node author: how types reach a node, when adapters are inserted, and how to write an adapter.

## Implementations

A node identifier can have several implementations, one per instantiation of its `#[implementations(...)]` list.
Each implementation has a *signature*, consisting of its input types and its output type.
An input declared as `impl Node<Context, Output = T>` contributes `T`, the type it evaluates to.

## Types flow downstream

Typing runs as the graph is lowered, so a node is typed after every node that feeds it.
A value input has the type of its value, and a node input has the output type selected for the node that feeds it.
With all input types known, the compiler selects the implementation whose signature accepts them, and that implementation's output type is what the node's consumers receive.
For example, a node with an implementation for two `Item<f64>` inputs that receives two `Item<f64>` wires gets that implementation, no adapters, and `Item<f64>` as its output.

## Adapters

If no signature accepts the arriving types directly, the compiler tries to make one fit by inserting nodes on the inputs.
We call such nodes *adapters*.
There are two kinds:

- A *conversion* changes the element type, for example by embedding an `Item<Vector>` into an `Item<Graphic>` or by casting an `Item<f64>` to an `Item<u32>`.
- A *rank adapter* changes the rank of the wire, for example by raising an `Item<T>` to a one-element `List<T>`.

An input gets at most one conversion and at most one rank adapter, in either order.
Adapters appear in the compiled graph as nodes of their own, and only on the inputs that need them.

## Declaring adapters

A node becomes an adapter by declaring its kind in the node macro.
Its first input is the wire it adapts, and its output is the type it turns that wire into:

```rs
/// Raises an `Item` wire onto a `List` connector as its one-element list.
#[node_macro::node(transient, skip_impl, adapter(rank))]
fn item_to_list<'i, T: 'i + Send>(_: impl Ctx, value: Item<T>) -> List<T> {
	value.into()
}
```

Each implementation of the node is one possible step, from the type of its first input to its output type.
Adapters are usually `transient`.
A transient node has no category, so users can't place it, and since it never appears in a saved document it needs no version or migrations.

An adapter may need more than the wire, such as an executor to render with.
We call its other inputs *secondary inputs*.
The compiler fills them in where it inserts the adapter, using the field attributes the node macro already knows:

```rs
/// Renders graphical content where it is visible in the context's footprint, at the footprint's resolution, so it can feed an input that expects a raster image.
#[node_macro::node(transient, adapter(conversion), placeholder = pending_auto_raster)]
async fn auto_rasterize<T: Into<Graphic> + Send + 'static>(
	ctx: impl Ctx + ExtractFootprint,
	#[implementations(List<Graphic>, List<Vector>, List<Color>, List<Gradient>)] content: T,
	#[scope(wgpu_executor::IDENTIFIER)] executor: Item<::wgpu_executor::WgpuExecutor>,
) -> Result<Item<Raster<CPU>>, NodeError> {
```

Here the executor comes from the scope where the adapter is inserted, as it would for a node the user placed there.

## Choosing between plans

Often more than one way fits: several implementations, or several adapter combinations for one implementation, accept the arriving types.
The compiler then picks the cheapest.
Costs compare in the following order, and a level only matters if all levels before it are equal:

1. The number of adapters that read the context, such as `auto_rasterize`.
2. The number of *two-way* conversions, which convert to a type that can be converted back, such as between numeric types.
3. The number of one-way conversions, such as embedding a `Vector` into a `Graphic`.
4. The number of rank adapters.

Two errors can result.
If no implementation accepts the arriving types, even with adapters, the node reports `NoImplementation`.
If two different plans tie for the lowest cost, it reports `AmbiguousImplementation`.

# Reference-level explanation

This section follows a node from the registry to its inserted adapters.
It first describes how signatures and adapters are prepared when the registry is interned, then how a selection is found, and finally how the selection becomes IR nodes.

## Signatures

The registry description lists one signature per implementation.
When the registry is interned, each input type of the form `Context -> T` is replaced by `T`, as described in the guide.
Every input is also marked as *concrete* if it contains no generic parameters, which lets the search below reject a signature before it binds any generics.

## Adapter registration

The node macro records `adapter(conversion)` or `adapter(rank)` in the node's `NodeFlags`.
When the registry is described to the compiler, each adapter node gets an `AdapterDescription` with its kind and its secondary inputs.
Each input after the first becomes a secondary input according to its value source.
An input marked `#[scope(key)]` becomes a scope input, and a source ID or node path input becomes a reflection.

From these descriptions the interned registry builds its *adapter edges*: one edge per adapter implementation, from the type of its first input to its output type.
An implementation gets no edge if its number of secondary inputs doesn't match the description, or if its output type equals its first input's type, since it could never change a type.
A conversion edge is marked two-way if its output type can reach its input type again through conversion edges.

## Selection

Many nodes share an identifier and input types, so selections are memoized per identifier and list of input types in the `SelectionCache`.
This cache lives in the `CompileCache` next to the interned registry.
The registry does not change while a cache exists, so a selection stays valid for the cache's whole lifetime, across documents and recompiles.

To find a selection, the compiler first tries an exact match.
If every signature of the identifier is fully concrete and exactly one of them has the arriving input types, that signature is selected without searching.
Otherwise the compiler computes the coercions of each arriving type, described next, and searches for the cheapest way to match a signature with them.

## Coercions

We call the types an arriving type can become on an input its *coercions*, each together with the adapters that produce it.
They are:

- the type itself, with no adapter;
- the output of one conversion or one rank adapter;
- the output of a conversion followed by a rank adapter, or of a rank adapter followed by a conversion.

Two conversions or two rank adapters are never chained.
An adapter counts as reading the context if its node declares that it reads any context feature.
For each reachable type only the cheapest coercion is kept, and the coercions are sorted cheapest first.
They depend only on the arriving type and the registry, so they are cached per type in the `CoercionCache`.

## Matching a signature

An *assignment* picks one coercion for each input of a signature.
The search looks for the cheapest assignment whose types the signature accepts.

A signature is skipped right away if one of its concrete input types is not among the coercions of the type arriving at that input.
For inputs with generic parameters, the search tries the coercions cheapest first and unifies each with the signature's input type.
Unification binds a generic parameter to the type it meets, requires a later occurrence of the same parameter to meet the same type, and descends into function, `Item` and `List` types.
The search is branch and bound: it abandons a partial assignment once it costs more than the cheapest complete one found so far.
A complete assignment yields the output type by substituting the bindings into the signature's output.

Each signature yields its cheapest assignment, and among these the lowest cost wins.
The selection is ambiguous if two signatures tie for the lowest cost, or if one signature reaches that cost with two assignments that differ in their input or output types.

## Materialization

A selection records, per input, the adapters to insert.
Lowering builds each adapter as a proto node in order, feeding it the wire and its secondary inputs, and then builds the selected node from the adapted wires.

Secondary inputs belong to the node that receives the adapted wire, not to the adapter's own position, so they are resolved for that node:

- A scope input is bound to the closest injection of its key around that node's instance, like a scope input of the node itself.
- A reflection input reflects that node's instance path, together with the index of the adapted input.
  Two adapters on different inputs of one node therefore get distinct source IDs, so their async results are tracked separately.
- A value input becomes a constant.

The resolved secondary inputs must have the types the adapter's signature declares, or lowering reports `MismatchedAdapterInput`.
A selection is shared by every node with the same identifier and input types, but scope bindings and instance paths depend on where the node is.
So a selection only records which adapters to insert, and their secondary inputs are resolved again at every node that uses it.

# Drawbacks

- Selection is local: a node's implementation depends on its inputs, never on its consumers.
  A chain of nodes with both CPU and GPU implementations feeding a GPU-only consumer stays on the CPU and converts at the end.
- Registering a new implementation or adapter can change what existing documents select, without any record in the document.
- A wire gets at most two adapters, so types that need a longer route cannot connect.

# Rationale and alternatives

- Inserting conversions before typing is what the legacy preprocessor does, with the problems listed in the motivation.
- Chaining conversions transitively would connect more types, but makes the chosen route hard to predict and to keep stable as adapters are added.
  C++ allows one user-defined conversion per argument, and Scala 3 retreated from chained implicits for the same reason.
- Costs are compared level by level rather than summed into one number.
  Any number of rank adapters costs less than one one-way conversion, any number of one-way conversions less than one two-way conversion, and any number of conversions less than one adapter that reads the context.

# Unresolved questions

- Whether documents should pin the implementations they resolved to, so a newly registered implementation becomes a visible migration instead of a silent change.
- Whether the registry can be checked for ambiguous selections ahead of time.

# Future possibilities

- Backward commitment: propagating the set of types a wire may carry downstream and committing from the consumers' demand upstream, so GPU-only consumers can pull a chain onto the GPU.
- Context features per implementation instead of per identifier, so nullification uses what the selected implementation reads.
