## MODIFIED Requirements

### Requirement: Client-only gRPC surface and opaque errors in subscription crate
`v2ray-rs-subscription` SHALL configure `tonic` with client-only features (omitting server and router features), reuse `futures.workspace = true` instead of a separate `futures-util` manifest entry, and keep `tonic` transport and status types private behind `ObservatoryError` (including removing public `From<tonic::transport::Error>` and `From<tonic::Status>` trait implementations).

#### Scenario: Subscription public API leaks no tonic types
- **WHEN** downstream crates (`v2ray-rs-ui`) match, convert, or format `ObservatoryError`
- **THEN** no public variant, trait impl, or method signature of `v2ray-rs-subscription` SHALL expose `tonic::Status` or `tonic::transport::Error`

#### Scenario: The subscription build enables only client transport
- **WHEN** Cargo resolves the normal dependency features for `v2ray-rs-subscription`
- **THEN** tonic's `channel` feature SHALL be enabled and its `server` and `router` features SHALL be disabled
