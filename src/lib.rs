// =============================================================================
//    Copyright (c) 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! # Qubit State Machine
//!
//! A small, thread-safe finite state machine for Rust.
//!
//! With the default feature set, this crate provides a generic state machine
//! (`StateMachine`), a typed dense machine (`TypedFastStateMachine`),
//! and a compact integer state machine (`FastStateMachine`)
//! built on dense `u64` codes and `FastCas`.
//!
//! # Cargo features
//!
//! - `standard` enables the generic `StateMachine` implementation and its
//!   `qubit-atomic`/`qubit-cas` dependencies.
//! - `fast` enables the `FastStateMachine` implementation and only its
//!   `qubit-fast-cas` dependency.
//! - The default feature set enables both implementations.
//!
//! Atomic state types remain owned by their respective crates. Import
//! `qubit_atomic::AtomicRef` or `qubit_fast_cas::FastCasState` directly
//! instead of through this crate.
//!
//! # Examples
//!
//! ```
//! # #[cfg(feature = "standard")]
//! # {
//! use qubit_atomic::AtomicRef;
//! use qubit_state_machine::StateMachine;
//!
//! #[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
//! enum State {
//!     New,
//!     Running,
//!     Done,
//! }
//!
//! #[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
//! enum Event {
//!     Start,
//!     Finish,
//! }
//!
//! let machine = StateMachine::builder()
//!     .add_states(&[State::New, State::Running, State::Done])
//!     .initial_state(State::New)
//!     .terminal_state(State::Done)
//!     .transition(State::New, Event::Start, State::Running)
//!     .transition(State::Running, Event::Finish, State::Done)
//!     .build()
//!     .expect("job state machine should be valid");
//!
//! let state = AtomicRef::from_value(State::New);
//! assert_eq!(machine.trigger(&state, Event::Start).unwrap(), State::Running);
//! assert_eq!(*state.load(), State::Running);
//! # }
//! ```

#![deny(missing_docs)]

#[cfg(all(doctest, feature = "standard"))]
#[doc = r#"
Standard-profile consumer examples. The behavior below is also exercised from
the included README and user guide when both implementation features are enabled.

```rust
use qubit_atomic::AtomicRef;
use qubit_cas::CasExecutor;
use qubit_state_machine::StateMachine;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum JobState { Queued, Running }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum JobEvent { Start }

let executor = CasExecutor::builder().max_attempts(1).no_delay()
    .build().expect("valid retry settings");
let machine = StateMachine::builder()
    .add_states(&[JobState::Queued, JobState::Running])
    .initial_state(JobState::Queued)
    .transition(JobState::Queued, JobEvent::Start, JobState::Running)
    .cas_executor(executor)
    .build().expect("valid transition table");
let state = AtomicRef::from_value(JobState::Queued);
let mut audit = Vec::new();

machine.trigger_with(&state, JobEvent::Start, |old, next| {
    audit.push((old, next));
}).expect("start transition commits");
assert_eq!(*state.load(), JobState::Running);
assert_eq!(audit, vec![(JobState::Queued, JobState::Running)]);
assert!(!machine.try_trigger(&state, JobEvent::Start));
```
"#]
mod standard_profile_examples {}

#[cfg(all(doctest, feature = "fast"))]
#[doc = r#"
Fast-profile consumer examples.

```rust
use qubit_fast_cas::{FastCasPolicy, FastCasState};
use qubit_state_machine::{FastStateMachine, FAST_STATE_MACHINE_DEFAULT_CAS_POLICY};

const QUEUED: u64 = 0;
const RUNNING: u64 = 1;
const SUCCEEDED: u64 = 2;
const FAILED: u64 = 3;
const START: u64 = 0;
const COMPLETE: u64 = 1;
const FAIL: u64 = 2;

let machine = FastStateMachine::builder()
    .state_count(4)
    .event_count(3)
    .initial_state(QUEUED)
    .terminal_states(&[SUCCEEDED, FAILED])
    .transition(QUEUED, START, RUNNING)
    .transition(RUNNING, COMPLETE, SUCCEEDED)
    .transition(RUNNING, FAIL, FAILED)
    .build().expect("valid raw state machine");
let tuned = FastStateMachine::builder()
    .state_count(4)
    .event_count(3)
    .initial_state(QUEUED)
    .terminal_states(&[SUCCEEDED, FAILED])
    .transition(QUEUED, START, RUNNING)
    .transition(RUNNING, COMPLETE, SUCCEEDED)
    .transition(RUNNING, FAIL, FAILED)
    .cas_policy(FastCasPolicy::spin(8))
    .build().expect("valid tuned state machine");

let state = FastCasState::new(QUEUED);
assert_eq!(machine.trigger(&state, START).expect("start"), RUNNING);
let tuned_state = FastCasState::new(RUNNING);
assert_eq!(tuned.trigger(&tuned_state, COMPLETE).expect("complete"), SUCCEEDED);
assert_eq!(machine.transition_target(QUEUED, START), Some(RUNNING));
assert_eq!(machine.state_count(), 4);
assert_eq!(machine.event_count(), 3);
assert!(machine.is_initial_state(QUEUED));
assert!(machine.is_terminal_state(SUCCEEDED));
assert_eq!(machine.cas_policy(), FAST_STATE_MACHINE_DEFAULT_CAS_POLICY);
assert_eq!(tuned.cas_policy(), FastCasPolicy::spin(8));
```

```rust
use qubit_state_machine::{DenseCode, TypedFastStateMachine, TypedFastStateMachineError};

#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status { Pending, Running, Done }
impl DenseCode for Status {
    const VALUES: &'static [Self] = &[Self::Pending, Self::Running, Self::Done];
    fn code(self) -> u64 { self as u64 }
}

#[repr(u64)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event { Start, Complete }
impl DenseCode for Event {
    const VALUES: &'static [Self] = &[Self::Start, Self::Complete];
    fn code(self) -> u64 { self as u64 }
}

let machine = TypedFastStateMachine::<Status, Event>::builder()
    .initial_state(Status::Pending)
    .terminal_state(Status::Done)
    .transition(Status::Pending, Event::Start, Status::Running)
    .transition(Status::Running, Event::Complete, Status::Done)
    .build().expect("valid task lifecycle");
let state = machine.create_state();
assert_eq!(machine.trigger(&state, Event::Start).expect("start"), Status::Running);
assert_eq!(machine.trigger(&state, Event::Complete).expect("complete"), Status::Done);
assert!(matches!(
    machine.trigger(&state, Event::Start),
    Err(TypedFastStateMachineError::UnknownTransition { .. })
));
```
"#]
mod fast_profile_examples {}

#[cfg(all(doctest, feature = "fast", not(feature = "standard")))]
#[doc = r#"
The standard state machine and its optional atomic dependency are unavailable
in a fast-only consumer.

```compile_fail
use qubit_state_machine::StateMachine;
```

```compile_fail
use qubit_atomic::AtomicRef;
```
"#]
mod fast_profile_feature_boundaries {}

mod transition;

pub use transition::Transition;

#[cfg(any(feature = "standard", feature = "fast"))]
mod diagnostics;
#[cfg(any(feature = "standard", feature = "fast"))]
pub use diagnostics::GraphDiagnostics;

#[cfg(feature = "fast")]
mod fast;
#[cfg(feature = "standard")]
mod standard;

#[cfg(feature = "fast")]
pub use fast::DenseCode;
#[cfg(feature = "fast")]
pub use fast::FAST_STATE_MACHINE_DEFAULT_CAS_POLICY;
#[cfg(feature = "fast")]
pub use fast::FAST_STATE_MACHINE_DEFAULT_MAX_TABLE_CELLS;
#[cfg(feature = "fast")]
pub use fast::FastStateMachine;
#[cfg(feature = "fast")]
pub use fast::FastStateMachineBuildError;
#[cfg(feature = "fast")]
pub use fast::FastStateMachineBuilder;
#[cfg(feature = "fast")]
pub use fast::FastStateMachineError;
#[cfg(feature = "fast")]
pub use fast::FastStateMachineResult;
#[cfg(feature = "fast")]
pub use fast::TypedFastState;
#[cfg(feature = "fast")]
pub use fast::TypedFastStateMachine;
#[cfg(feature = "fast")]
pub use fast::TypedFastStateMachineBuildError;
#[cfg(feature = "fast")]
pub use fast::TypedFastStateMachineBuilder;
#[cfg(feature = "fast")]
pub use fast::TypedFastStateMachineError;
#[cfg(feature = "standard")]
pub use standard::STATE_MACHINE_DEFAULT_CAS_MAX_ATTEMPTS;
#[cfg(feature = "standard")]
pub use standard::StateMachine;
#[cfg(feature = "standard")]
pub use standard::StateMachineBuildError;
#[cfg(feature = "standard")]
pub use standard::StateMachineBuilder;
#[cfg(feature = "standard")]
pub use standard::StateMachineError;
#[cfg(feature = "standard")]
pub use standard::StateMachineResult;

#[cfg(test)]
mod tests;

#[cfg(all(doctest, feature = "standard", feature = "fast"))]
#[doc = include_str!("../README.md")]
mod readme_en {}

#[cfg(all(doctest, feature = "standard", feature = "fast"))]
#[doc = include_str!("../README.zh_CN.md")]
mod readme_zh_cn {}

#[cfg(all(doctest, feature = "standard", feature = "fast"))]
#[doc = include_str!("../doc/user_guide.md")]
mod user_guide_en {}

#[cfg(all(doctest, feature = "standard", feature = "fast"))]
#[doc = include_str!("../doc/user_guide.zh_CN.md")]
mod user_guide_zh_cn {}
