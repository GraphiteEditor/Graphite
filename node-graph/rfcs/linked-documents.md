# Summary

A node can use a network that lives in another document.
We call such a node a *linked node* and the reference it holds a *link*.
Links let documents build on each other without copying, and they stay live: editing the linked document changes every document that uses it.
The new graph compiler is the first user of this mechanism.

# Motivation

Today a network can only be reused by copying it into another document.
A copy doesn't follow later changes to the original, and every copy has to be stored, hashed and compiled again.

The same limitation shows up inside the editor.
To render a document, the legacy pipeline wraps the document's network in a render network and compiles the combination as one network, so the document's own work can't be reused when only the wrapper changes, or the other way around.

Linking keeps each document whole and separate.
A document that needs another one refers to it, and the compiler combines them when it compiles.

# Guide-level explanation

## Links

A link names a document and a network in it, either the document itself or one of its network definitions.
A linked node behaves like any node implemented by a network: its inputs become the linked network's imports, and its outputs are the linked network's exports.
The only difference is where the network lives.

The linked network is not copied.
An edit inside it reaches every document that links to it at their next compile, while documents whose links lead to unchanged networks stay as they are and need no recompile.

## Context flows into linked documents

A node can read values that a surrounding network provides, through scope inputs.
Inside a linked document, the surrounding networks include the network that contains the linked node.
A linked document can therefore read what the document linking to it provides, and the same document can behave differently depending on where it is linked from.

On top of that, one document can be designated to provide values to every document, such as the editor's interfaces to the GPU and to stored resources.
Values provided closer to a node take precedence.

## Errors

A link to a document that isn't available is reported as an error on the linked node.
Documents that link to each other in a circle are reported as a cycle.

## First use: rendering a document

The new compiler renders a document by linking it into a small render document.
The render document holds the render pipeline and links the edited document as the pipeline's content.
Editing the document leaves the render document untouched and the other way around, so each is compiled and cached on its own.
Errors and introspection still name nodes by their path in the edited document, as if it were compiled alone.

# Reference-level explanation

Each open document has its own store in a *workspace*.
The workspace keeps a document's content hashes current, and a linked node's hash includes the content hash of the network it links to.
Before compiling, the workspace refreshes the stores so that every linked network is hashed before the documents that link to it.
The hashes therefore form one Merkle tree across documents: an edit to reachable network content changes the hashes from the edited network up through every document using it, and unrelated edits change nothing.

Compiling starts at one document and follows links into the stores of other documents as it reaches linked nodes.
Everything inside a linked network belongs to the linked document, so its values and errors carry that document's ID.

A link can be marked transparent, which leaves the linked node out of the node paths inside the linked document.
The render document uses this so that paths in the edited document stay unchanged.

# Drawbacks

- Compiling a document needs every document it links to; a missing one fails the linked node.
- Values provided to every document come from one designated document per workspace.

# Rationale and alternatives

- Copying networks between documents is simpler but loses changes to the original and multiplies the work of hashing and compiling.
- Wrapping a document in a larger network, as the legacy renderer does, ties the document's compile to the wrapper's.

# Unresolved questions

- How a saved document refers to another document, and what happens when the linked document isn't available.

# Future possibilities

- Libraries: shared documents of node networks that other documents link to.
- Documents that depend on other open documents, such as a layout that reuses artwork from a second file.
