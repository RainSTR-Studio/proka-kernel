//! Mailbox constant definitions.
/// `u64`: address of the 64-bit Rust stub (`trampoline::trampoline`).
pub const ENTRY: u64 = 0x30000;
/// `u64`: number of valid entries in the map.
pub const COUNT: u64 = 0x30008;
/// `u64[cpu_idx]`: kernel stack top for each core.
pub const STACKS: u64 = 0x30010;
/// `{u32 lapic_id, u32 cpu_idx}[]`: LAPIC id -> ProkaOS cpu index.
pub const MAP: u64 = 0x30810;
