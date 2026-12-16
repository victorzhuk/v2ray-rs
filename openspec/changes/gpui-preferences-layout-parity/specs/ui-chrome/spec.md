# Spec Delta

## ADDED Requirements

### Requirement: Preferences pages contain content within the viewport width
All Preferences sections (`System`, `Network`, `Routing`, `DNS`, `TUN`, `Anti-DPI`) SHALL constrain their scroll viewport, cards, setting rows, and wrapping control groups so no control or text clips horizontally past the right edge of the dialog at or above the 640px minimum window width.

#### Scenario: System settings remain visible at minimum window width
- **WHEN** the user opens Preferences to the System section in a 640px-wide window with multiple detected backends and multiple built-in themes
- **THEN** every row label remains readable without single-character vertical crushing and every right-side control (switches, theme choices, inputs, and Reset to Defaults) stays within the visible horizontal bounds

#### Scenario: Multi-option button groups wrap inside setting rows
- **WHEN** a setting row contains a group of theme choices, DNS presets, log levels, or backend options wider than the remaining row width
- **THEN** the control group SHALL wrap onto additional lines or stack beneath the label instead of pushing sibling rows off-screen

### Requirement: Backend selector displays compact version tags
The System Preferences proxy backend selector SHALL display each detected backend with a compact version label (backend name plus short version token) rather than the raw multi-token stdout version banner.

#### Scenario: Long xray version banner stays compact in selector
- **WHEN** backend detection reports `Xray 26.11.9 (Xray, Penetrates Everything.) cc94037-dirty (go1.27.5-X:nodwarf5 linux/amd64)`
- **THEN** the System backend button SHALL show a concise label such as `Xray 26.11.9` without overflowing the backend card

#### Scenario: No usable version token
- **WHEN** detection returns a banner without a version token
- **THEN** the selector SHALL show the backend name alone and retain the full detected details in a wrapping caption

### Requirement: Narrow Preferences remain operable
GPUI SHALL keep controls reachable by keyboard and pointer after vertical scrolling in both supported languages.

#### Scenario: Translated controls and long paths
- **WHEN** the user visits each of the six sections at 640x480 in English and Russian with long paths and backend banners
- **THEN** controls SHALL fit the content area without horizontal scrolling or clipping
- **AND** focus SHALL reveal each action and allow activation
