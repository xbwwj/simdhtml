# Design decisions

## No newtype for id

Newtype has been a common pattern for Rust, but not suitable for this project.
We use type alias instead of new tyoe for ids.

```rust
type NodeId = u32;

// instead of newtype
// #[repr(transparent)]
// struct NodeId(u32);
```

for the following reason:

1. Sometimes we need `Option<NonZero<NodeId>>`, which can saves us 1 or 2 instructions (cmp against 0) on the hot path, but impl `ZeroablePrimitive` is prohibited outside core.
2. Newtype forces a `Idx` generic on bitset (like rustc_index), which is overcomplicated for our project, and we do not want to pollute the crates-io names.
3. Newtype cause a significant performance regression for AttrId, even if lto is enabled.
