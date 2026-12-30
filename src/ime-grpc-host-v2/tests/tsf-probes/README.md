# Standalone TSF controls

The [COM control](com/) exercises Wine's TSF manager, a two-interface Rust sink and synchronous edit sessions. The separate [opt-in text service probe](tip/) shares an editor and projected candidate reader between native x64 and WoW64. It requires a matching local installation and an isolated sandbox.

Originally developed in the paired COM worktree under `cargo-winelib/tests/wow64/`. These are independent test applications, not upstream generator tests, production host code or an alternate transport. Both use the same prepared local Winelib sources as the direct host. Do not run either in an existing prefix. Keep the TIP control's [host license](tip/LICENSE-host) with the source. Use `--manifest-path` on each standalone workspace, not blanket host integration tests. These controls do not replace the direct host's `IME_TSF_CONTROLS` checks or the live RPC suite.
