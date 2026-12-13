# Spec Delta

## MODIFIED Requirements

### Requirement: Repository documentation reflects workspace boundaries and release assets
`docs/ARCHITECTURE.md`, `docs/RELEASE.md`, and `CONTRIBUTING.md` SHALL describe the nine-crate workspace and direct Cargo dependencies. They SHALL distinguish Cargo dependencies from executable invocations. They SHALL describe `process::session` supervision and connect-time DNS pinning, `WorkspaceStore` and `subscription_blobs/` storage, `v2ray-rs.install` release assets, the tested workspace Rust floor, `protobuf-compiler` setup, bounded test execution, and `.agents/skills/` paths.

#### Scenario: Architecture and contributor docs match Cargo manifests and file tree
- **WHEN** `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, and `CONTRIBUTING.md` are cross-checked against `Cargo.toml`, `crates/*/Cargo.toml`, and `.github/workflows/release.yml`
- **THEN** all documented crate dependencies, module paths, Rust version floors, system build packages, and release artifact names SHALL match the repository

#### Scenario: Renderer adoption changes the compiler requirement
- **WHEN** a renderer requires a newer supported compiler
- **THEN** the workspace Rust floor, toolchain pin, CI, packaging builds and contributor instructions SHALL agree on a tested combination before integration
- **AND** default, alternate and combined feature checks SHALL build on the documented toolchain while both frontends exist
