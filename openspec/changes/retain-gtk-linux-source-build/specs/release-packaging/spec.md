## ADDED Requirements

### Requirement: Linux GTK remains available as a source build

The project SHALL retain the GTK implementation, its optional dependencies, resources and both frontend features across releases. CI SHALL continue to check and test the GTK frontend separately.

#### Scenario: A contributor selects GTK after GPUI promotion

- **WHEN** a contributor runs `cargo build --locked --release -p v2ray-rs-ui --no-default-features --features gtk-ui,geodata-fetch` on a supported GTK development host
- **THEN** the resulting executable SHALL launch GTK with geodata fetching enabled and exclude GPUI

#### Scenario: A contributor enables both frontend features

- **WHEN** a contributor builds with both `gtk-ui` and `gpui-ui` enabled
- **THEN** the executable SHALL launch GPUI without starting a second frontend

#### Scenario: The first GPUI release completes observation

- **WHEN** the next release candidate passes the package and rollback checks
- **THEN** standard Linux packages SHALL continue to ship only GPUI without GTK dependencies
- **AND** the documented GTK source build and its CI coverage SHALL remain available

#### Scenario: A blocking regression requires rollback

- **WHEN** the release review finds a blocking regression
- **THEN** the project SHALL pause rollout and preserve the verified GTK rollback artifact and historical installer checks
- **AND** the current GTK source build SHALL remain available
