# Qubit State Machine User Guide

[中文版](user_guide.zh_CN.md) · Applies to version 0.11

## Purpose and Audience

This guide is for Rust developers modeling a job, service, device, or other
finite lifecycle with explicit allowed transitions. It covers the public
`StateMachine`, `FastStateMachine`, and `TypedFastStateMachine` APIs. It does
not turn this crate into a workflow scheduler or a cross-resource transaction.

## Conceptual Model

An immutable machine owns the registered states, the unique initial state,
terminal-state markers, and transition rules. A separately owned state cell
holds one object's current state. Multiple objects can share the same machine
while keeping independent state cells. Typed cells are created by a machine and expose reads without
setters or raw access; machines with the same state type may share a cell, since cells are not bound
to a machine identity.

The Standard machine stores enum-like values in `qubit_atomic::AtomicRef` and
uses synchronous `qubit-cas` execution. The Fast machine stores dense `u64`
codes in `qubit_fast_cas::FastCasState`; the typed Fast machine checks those
codes against each type's `DenseCode::VALUES`.

## Scenario: Start and Audit a Job

Suppose a worker must move a job from `Queued` to `Running` and record an audit
entry only after the state commit succeeds. A repeated `Start` must be
reported as a rejected transition.

## Installation and Minimal Configuration

The Standard-only setup keeps the dependency surface small:

```toml
[dependencies]
qubit-state-machine = { version = "^0.13", default-features = false, features = ["standard"] }
qubit-atomic = "0.19"
qubit-cas = "0.12.9"
```

Use Rust 1.100.1 or newer. The registry dependency example requires matching
published versions. For sibling local checkouts, use the paths and version
constraints shown in the [README installation example](../README.md#installation).
Other declarations for the same packages in this project should use consistent
package sources. The default feature set enables both `standard` and `fast`.

## Core Workflow

Define small `Copy + Eq + Hash + Debug` state and event types, register the
states, select exactly one initial state, add transitions, and build the
immutable table. Create a state cell for each job and use `trigger_with` when
the successful transition needs an audit callback:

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

The observable result is one committed state change and one audit entry. Use
`trigger` or `trigger_with` when the caller must distinguish a rejected
business transition from a CAS execution failure; use `try_trigger` or
`try_trigger_with` when all failures may be collapsed to `false`.

## Advanced Usage

`cas_executor` injects a validated synchronous executor. `cas_strategy` selects
`LatencyFirst`, `ContentionBackoff`, or `ReliabilityFirst`; the last call that
sets the executor or strategy wins. The default permits 16 immediate attempts with
no operation or total wall-clock budget. Inspect the installed executor with
`machine.cas_executor()`, including `max_attempts()`, `max_operation_elapsed()`,
and `max_total_elapsed()`. `LatencyFirst` uses smaller retry limits and soft elapsed-time budgets;
synchronous execution can exceed a soft budget after an attempt has been admitted. A terminal CAS
failure remains distinct from a rejected business transition.

Use `FastStateMachine` when states and events are dense `u64` codes and the
flat transition table is appropriate. Use `TypedFastStateMachine<S, E>` when
compile-time state and event types are useful; its `DenseCode::VALUES` list
must be complete and unique. All three machine types provide
`diagnose_graph()` for offline reachability analysis; it does not change build
validity.

Fast builders allocate `state_count * event_count` cells and default to a
limit of `1_048_576`. Set `max_table_cells(limit)` to tune this bound; a
larger table requires roughly `8 * state_count * event_count` bytes for its
primary `u64` storage, excluding flags and container overhead.

### Typed Fast Task Lifecycle

This is a standalone Fast-only example. Its dependency configuration replaces
the Standard-only configuration above. To use both examples in one project,
enable both `standard` and `fast` and keep the Standard example's direct
`qubit-atomic` and `qubit-cas` dependencies.

```toml
[dependencies]
qubit-state-machine = { version = "^0.13", default-features = false, features = ["fast"] }
```

For a fixed task lifecycle, give states and events separate types. The machine
validates their dense codebooks during `build`, then creates one state cell per
task. As in `rs-executor`, use `trigger` when an undefined business transition
must be distinguished from an unexpected CAS failure:

```rust
use qubit_state_machine::DenseCode;
use qubit_state_machine::TypedFastStateMachine;
use qubit_state_machine::TypedFastStateMachineError;

fn main() {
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
}
```

Only the state code is published by the CAS commit. If a completed task also
publishes a result, coordinate that result separately; reaching `Done` alone
does not prove the result is already available.

## Errors and Diagnostics

Build errors cover missing definitions, conflicting duplicate transitions, an invalid initial state,
and transitions that violate the registered state or terminal-state rules. For example, a transition
target that was not registered is rejected during `build`; callers should inspect the returned
`StateMachineBuildError::TransitionTargetNotRegistered` (or the relevant build error variant) rather than treating an invalid table as a runtime rejection.
At runtime, Standard returns `UnknownState`, `UnknownTransition`, or
`CasFailure`; the latter retains the CAS failure kind and attempt count,
including exhausted conflicts or soft budgets. Fast returns `UnknownState`,
`UnknownTransition`, or `CasConflict`. Typed Fast reports `InvalidEventCode`,
`UnknownTransition`, `CasConflict`, or `InvalidStateCode` directly; only Typed
Fast build errors use the `Raw` wrapper.

Standard performs an initial state/transition check before entering the CAS
executor. A rejection from this first snapshot is returned even when the
executor has a zero elapsed-time budget. If the check passes, executor
admission may still fail; each admitted attempt reloads the state and
recomputes the transition. The initial check does not bind the operation to
that snapshot.

When a CAS conflict occurs, all three machines may retry according to their
configured policy and recompute the same event's successor from the newly
observed state. A call is not bound to the source state it first observed. For
example, with `A --Advance--> B` and `B --Advance--> C`, a call that first
observes A may commit B→C after a competing caller commits A→B. If the new
state has no transition for the event, the retry may instead return a business
rejection. Cycles do not guarantee ABA detection: observing the same state
value does not prove that no intermediate transition occurred. If an operation
must be tied to its original source state or lifecycle generation, coordinate
it with additional synchronization or a version protocol; a separate state
read before `trigger` does not make that condition atomic.

`trigger_with` invokes its callback once after a successful commit, including a
self-transition, and callbacks may reenter the machine. A callback panic propagates and does not roll back the state.
Concurrent callback order is unspecified, and a fresh read inside a callback
may see a later commit; use the callback's `old` and `new` arguments for the
audit record.

### Graph Diagnostics

The two sets in [`GraphDiagnostics` in the API Reference](https://docs.rs/qubit-state-machine) answer different questions: `unreachable_states()` lists registered states that cannot be reached from the initial state, while `states_without_terminal_path()` lists states from which no explicit terminal state can be reached. Here, state `0` means running, `1` means stopped, and `2` means a maintenance state not yet connected to the lifecycle. The transition from `0` to `1` uses event `0`.

```rust
use qubit_state_machine::StateMachine;

let service = StateMachine::<u8, u8>::builder()
    .add_states(&[0, 1, 2])
    .initial_state(0)
    .terminal_state(1)
    .transition(0, 0, 1)
    .build().expect("valid service rules");
let report = service.diagnose_graph();
assert_eq!(report.unreachable_states().len(), 1);
assert!(report.unreachable_states().contains(&2));
assert_eq!(report.states_without_terminal_path().len(), 1);
assert!(report.states_without_terminal_path().contains(&2));

let ongoing = StateMachine::<u8, u8>::builder()
    .add_state(0)
    .initial_state(0)
    .transition(0, 0, 0)
    .build().expect("a lifecycle without terminal states is valid");
let report = ongoing.diagnose_graph();
assert!(report.unreachable_states().is_empty());
assert_eq!(report.states_without_terminal_path(), &[0]);
```

Graph diagnosis reads the rules and does not change any running cell. Its report also does not automatically reject a successful build. A batch application that requires every state to be reachable and able to finish can treat either finding as a startup error. A continuously running service may instead treat states without a terminal path as expected information when its lifecycle is intended to continue indefinitely.

## Troubleshooting

`try_trigger_with` does not call its callback when the transition fails; its `false` result
combines business rejection and execution failure. When that distinction matters, use `trigger_with`
and match the detailed error.

- If `build` fails, check that the initial state is registered. Standard and
  Raw Fast builders use the final initial-state setting. For Typed Fast, the
  last valid initial state wins only if no earlier input failed membership
  validation. A later valid setting does not clear the first input error;
  create a new builder to recover. Terminal states have no outgoing
  transitions, and every transition endpoint is registered.
- If triggering fails, match the detailed error before deciding whether a CAS
  conflict or a business rejection is retryable.
- If latency increases, inspect synchronous retry delays and contention; use
  a bounded strategy and measure the workload rather than making retries
  unbounded.
- For Fast machines, verify every code is within the configured state/event
  range. For typed Fast machines, verify `code()` matches the index in
  `DenseCode::VALUES`.

## Limitations and Best Practices

Rules are immutable after `build`, but each job still needs its own state cell.
CAS only atomically commits the state; result delivery, hook ordering, and
business payload synchronization remain the caller's responsibility. An executor terminal flag can
become visible before its result is published. A monitor that jointly protects queues, counters, and
lifecycle should remain coordinated as one domain rather than be split across an independent state cell. The
synchronous trigger path does not provide async execution or external
transaction coordination. This crate is a finite state machine, not a complete
workflow engine.

## Further Reading

- [README](../README.md)
- [中文用户手册](user_guide.zh_CN.md)
- [API Reference](https://docs.rs/qubit-state-machine)
