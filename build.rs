// `sqlx::migrate!()` (in `src/core/db/mod.rs`) copies `migrations/` into the binary at
// compile time, but Cargo doesn't know the crate depends on that folder: this
// makes it rebuild when a migration is added or changed.
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
