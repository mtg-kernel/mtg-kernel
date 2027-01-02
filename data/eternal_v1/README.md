# Eternal copy forms

For Phyrexian Metamorph to copy a face-down creature, build with
`eternal-anonymous-copy-fixtures`. This works when Metamorph is cast and when
Metamorphosis Fanatic returns it. The v2 catalog appends one non-deckable
definition after Eternal, or after Popular when both features are enabled.
Existing card IDs keep their meanings. The form has no name, color, cost,
subtypes or abilities. Metamorph enters face up as a 2/2 artifact creature
and is still a physical card. The donor stays face down. The artifact type
is part of this form so further token copies keep it. Esika's Chariot can
target a token made from the form. The physical Metamorph and Phantasmal
Image remain ineligible even while using that same definition.

The v1 catalogs used by the frozen Cube tables do not have that form.
They report `AnonymousMetamorphOutsideCatalogV1` if the player chooses the
face-down permanent. Declining still works. On every other noncast entry,
directly selecting a face-down donor remains unsupported in both versions.

The two catalogs have different card database hashes. Use the original
`eternal-fixtures` feature for the existing Cube table and replay checks.
To exercise the paid cast, Fanatic, Image, Reanimate, and both registry
orders, run the following focused tests from the workspace root.

```sh
cargo test --locked -p mtg-kernel --features eternal-fixtures --test eternal_integration -- anonymous_metamorph fanatic_face_down
cargo test --locked -p mtg-kernel --features eternal-anonymous-copy-fixtures --test eternal_integration -- anonymous_metamorph fanatic_face_down eternal_registry_follows
cargo test --locked -p mtg-kernel --features popular-202612-fixtures,eternal-anonymous-copy-fixtures --test eternal_integration -- anonymous_metamorph fanatic_face_down eternal_registry_follows
```
