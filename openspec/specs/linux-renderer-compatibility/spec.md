# linux-renderer-compatibility Specification

## Purpose

Define which Linux build, display, input and performance checks protect the desktop client when its rendering stack changes.

## Requirements

### Requirement: Reproducible renderer qualification
A candidate renderer SHALL be evaluated in isolation before adoption. The record SHALL identify the exact compiler, locked crate sources and features, system dependencies, measured hosts and pass, hold or reject verdict. A passing result requires a reproducible build with one compatible renderer family and an accepted compiler floor.

#### Scenario: An incompatible dependency set resolves
- **WHEN** the controls and application resolve distinct incompatible renderer types or the agreed compiler cannot build them
- **THEN** qualification SHALL remain blocked and the default release SHALL stay unchanged

#### Scenario: The exercise uses synthetic data
- **WHEN** the qualification harness is launched
- **THEN** it SHALL use disposable paths and fixtures without opening a user profile, starting a proxy, invoking a helper or changing the installed application

### Requirement: Real Linux desktop compatibility
A renderer candidate SHALL demonstrate interactive frames, keyboard and pointer input, accessible controls, text composition, clipboard, scaling, tray restoration and clean exit on native Wayland and X11. Evidence SHALL distinguish hardware and software rendering. A missing required environment SHALL leave the verdict incomplete.

#### Scenario: Window exists without working controls
- **WHEN** a smoke test finds a window but cannot verify a rendered state change after input
- **THEN** the run SHALL fail even if the process stays alive

#### Scenario: Display or adapter cannot be used
- **WHEN** a graphical launch cannot open the selected display or initialize a compatible renderer
- **THEN** it SHALL exit unsuccessfully with actionable diagnostics and no hidden session or helper process

### Requirement: Comparable evidence for a renderer change
A decision to adopt a renderer SHALL include matched baseline and candidate measurements of launch, input latency under load, memory and idle CPU, including the tray-only state. When the baseline is saturated, the input latency verdict SHALL use the absolute candidate budgets alone, and the record SHALL name the saturation. The record SHALL identify the workload, repetitions, predeclared budgets, measured benefit and any regressions.

#### Scenario: Smooth demo lacks a baseline
- **WHEN** baseline results, a required desktop run or acceptance budgets are missing
- **THEN** the candidate SHALL remain on hold and the release default SHALL stay unchanged

#### Scenario: A measured improvement breaks a mandatory workflow
- **WHEN** scrolling improves but keyboard access, screen reader actions, tray recovery or clean exit fails
- **THEN** the candidate SHALL NOT qualify until that failure is fixed and retested

#### Scenario: The latency clock starts after injection
- **WHEN** input latency is scored
- **THEN** the clock SHALL start before the injector delivers the input, the injector duration SHALL be recorded per action, and each scored action SHALL be one input event

#### Scenario: The workload feed is not running for the whole window
- **WHEN** a run starts before the workload feed advances, or the candidate feed falls below the declared rate, or the baseline feed falls below its declared floor without a CPU-bound main thread
- **THEN** the run SHALL be unmeasured and SHALL NOT count toward the repetition budget

#### Scenario: The baseline is saturated by the keyed workload
- **WHEN** a baseline run feeds below its declared floor and its main thread holds the predeclared CPU-bound share, a mean of 90 % or more over the measure window read from `/proc/<pid>/task/<pid>/stat`, with the share declared before the scored run
- **THEN** the run SHALL be recorded as saturated, its latency SHALL be reference only and excluded from the matched comparison, each repetition SHALL still hold one baseline run, the candidate SHALL pass or fail on its absolute budgets alone, and the candidate feed floor SHALL NOT change

#### Scenario: The record names the tested artifact
- **WHEN** a matrix certifies a candidate
- **THEN** the record SHALL carry the revision, the candidate SHA-256, every gate status and the CI run that built the candidate
