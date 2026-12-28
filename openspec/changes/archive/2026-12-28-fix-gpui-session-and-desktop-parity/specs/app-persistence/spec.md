## MODIFIED Requirements

### Requirement: Reopened Preferences preserve concurrent saves
The settings writer SHALL process Preferences submissions in submission order. It SHALL compare the expected baseline snapshotted at submission time against current settings, including during quit and restart, without mutating a shared dialog baseline inside the writer on conflict. It SHALL preserve connection history independently of dialog edits. Preferences SHALL reject NFQUEUE zero before submission. A rejected write or a failed receipt SHALL be visible and SHALL NOT be described as saved. Preferences SHALL reconcile from the latest successful receipt, not a superseded result. GTK System, Network, and TUN pages SHALL suppress edit emission during rollback and synchronize controls to reconciled values.

#### Scenario: An earlier dialog finishes saving after Preferences reopens
- **WHEN** a second dialog submits a conflicting edit from an older baseline
- **THEN** the writer SHALL keep the earlier commit and report a conflict
- **AND** the dialog SHALL reconcile to the latest saved settings and permit a retry that preserves both changes

#### Scenario: GTK Network preset rollback emits no spurious save
- **WHEN** `reconcile_settings` restores `real_delay` preset selection or System/Network/TUN fields in GTK
- **THEN** no follow-up write SHALL be emitted and all controls SHALL display the restored values

#### Scenario: Save fails or the receipt cannot be delivered
- **WHEN** the writer rejects an edit or the receipt fails
- **THEN** Preferences SHALL report the failure and SHALL NOT claim the edit was saved

#### Scenario: NFQUEUE zero
- **WHEN** the user enters an NFQUEUE number of zero
- **THEN** Preferences SHALL show a validation error and SHALL NOT submit the edit
