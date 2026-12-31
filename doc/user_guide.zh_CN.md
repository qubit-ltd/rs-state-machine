# Qubit State Machine 用户手册

[English](user_guide.md) · 适用于 0.11 版本

## 手册目标与读者

本手册面向需要为任务、服务、设备或其他有限生命周期明确规定状态转换的 Rust 开发者。
内容覆盖公开的 `StateMachine`、`FastStateMachine` 和 `TypedFastStateMachine` API。
本库是有限状态机，不负责工作流调度，也不提供跨资源事务。

## 概念模型

构建完成的 machine 保存已注册状态、唯一初态、终态标记和转换规则，之后规则不可变。
每个任务单独持有一个当前状态单元；多个任务可以共享同一份 machine，而不会共享当前状态。
强类型状态单元由 machine 创建，只公开读取，没有 setter 或 raw 访问；同一种状态类型的不同 machine
可以共用状态单元，因为状态单元不绑定 machine 身份。

标准版把枚举风格的值存放在 `qubit_atomic::AtomicRef` 中，通过同步的 `qubit-cas` 执行更新。
Fast 版把连续的 `u64` 编码存放在 `qubit_fast_cas::FastCasState` 中；强类型 Fast 版还会根据
每种类型的 `DenseCode::VALUES` 校验编码。

## 贯穿场景：启动任务并记录审计

假设 worker 需要把任务从 `Queued` 转为 `Running`，并且只有状态提交成功后才能写入审计记录。
如果再次收到 `Start`，则应将其作为不允许的转换处理。

## 安装与最小配置

只使用标准版时，可以采用下面的依赖配置：

```toml
[dependencies]
qubit-state-machine = { version = "^0.13", default-features = false, features = ["standard"] }
qubit-atomic = "0.19"
qubit-cas = "0.12.9"
```

项目要求 Rust 1.100.1 或更新版本。Registry 依赖示例要求对应版本已发布。
本地同级 checkout 的路径和版本约束见[README 安装示例](../README.zh_CN.md#安装)；
同一项目中相同 package 的其他声明应使用一致的来源。默认 feature 集同时启用
`standard` 和 `fast`。

## 核心工作流

先定义实现 `Copy + Eq + Hash + Debug` 的小型状态和事件类型，再注册状态、指定唯一初态、添加转换规则，
最后构建不可变规则表。每个任务创建自己的状态单元；需要在成功转换后记录审计时使用 `trigger_with`：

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

运行结果是一次成功的状态提交和一条审计记录。调用方需要区分业务规则拒绝与 CAS 执行失败时，
使用 `trigger` 或 `trigger_with` 并检查错误；不需要区分时，使用 `try_trigger` 或 `try_trigger_with`，
它们会把失败压缩为 `false`。

## 进阶用法

`cas_executor` 用于注入已校验的同步 executor；`cas_strategy` 可选择 `LatencyFirst`、
`ContentionBackoff` 或 `ReliabilityFirst`。最后一次设置 executor 或 strategy 的调用生效。
默认配置为 16 次立即尝试，不设置操作或总墙钟预算。构建后可通过 `machine.cas_executor()` 查看实际配置，
包括 `max_attempts()`、`max_operation_elapsed()` 和 `max_total_elapsed()`。`LatencyFirst` 使用较小的
重试上限和软性耗时预算；某次尝试获准后，同步执行仍可能超过软性预算。CAS 终止失败仍与业务上的未定义转换区分。

当状态和事件可以编码为连续的 `u64`，且适合使用平铺转换表时，选择 `FastStateMachine`。
需要编译期区分状态和事件类型时，选择 `TypedFastStateMachine<S, E>`；其 `DenseCode::VALUES` 必须完整且不重复。
三种 machine 都提供 `diagnose_graph()` 做离线可达性分析，但该分析不会改变构建是否合法。

Fast 构建器按 `state_count * event_count` 分配转换表，默认上限为 `1_048_576` 个单元格。
可用 `max_table_cells(limit)` 调整这个边界；主要的 `u64` 表存储约占
`8 * state_count * event_count` 字节，不含终态标记和容器开销。超过上限时，Raw Fast 的构建会返回
`FastStateMachineBuildError::TransitionTableLimitExceeded`；Typed Fast 会将同一错误包装为
`TypedFastStateMachineBuildError::Raw`。

### 强类型 Fast 任务生命周期

这是一个独立的 Fast-only 示例；此处依赖配置会替换上面的标准版配置。
如果要在同一项目中运行两种示例，请同时启用 `standard` 和 `fast`，并保留标准版示例直接使用的
`qubit-atomic` 与 `qubit-cas` 依赖。

```toml
[dependencies]
qubit-state-machine = { version = "^0.13", default-features = false, features = ["fast"] }
```

固定的任务生命周期可以让状态和事件分别使用独立类型。`build` 会校验稠密编码表，
然后每个任务由 machine 创建独立状态单元。与 `rs-executor` 的做法一样，
需要区分业务上不允许的转换和意外 CAS 失败时使用 `trigger`：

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

CAS 提交只发布状态编码。若任务完成时还要发布结果，调用方仍须单独协调；
进入 `Done` 并不保证此时已经能读取结果。

## 错误与诊断

构建错误涵盖缺少定义、目标不同的冲突重复转换、初态无效，以及违反状态注册或终态规则的转换。
例如，转换目标未注册时会在 `build` 阶段被拒绝；调用方应检查返回的 `StateMachineBuildError::TransitionTargetNotRegistered`（或相应构建错误变体），
而不是把无效规则表当作运行时拒绝。
标准版运行时会返回 `UnknownState`、`UnknownTransition` 或 `CasFailure`；后者保留 CAS 失败类别和尝试次数，
包括冲突或软性耗时预算耗尽的情况。Raw Fast 返回 `UnknownState`、`UnknownTransition` 或 `CasConflict`。
强类型 Fast 运行时直接区分 `InvalidEventCode`、`UnknownTransition`、`CasConflict` 和 `InvalidStateCode`；
只有强类型 Fast 的构建错误使用 `Raw` 包装。

Standard 在进入 CAS 执行器前，先对初次读取的状态和转换进行检查。该快照上的业务拒绝直接返回，即使执行器耗时预算为零也不会被预算错误替代。初次检查通过后，执行器仍可能拒绝准入；每次获准的尝试都会重新读取状态并计算转换。初次检查并不将操作绑定到该快照。

发生 CAS 冲突后，三种机器都可能按配置策略重试，并从新观察到的状态重新计算同一事件的后继；一次调用并不绑定最早观察到的源状态。
例如，规则包含 `A --Advance--> B` 和 `B --Advance--> C` 时，某次最初观察到 A 的调用，可能在竞争调用先提交 A→B 后，重试并提交 B→C。
若新状态没有该事件的转换，重试也可能返回业务拒绝。循环不保证检测 ABA：再次观察到相同状态值，并不证明中间未发生转换。
若操作必须绑定原始源状态或生命周期轮次，调用方需要额外同步或版本协议；先单独读取状态再调用 `trigger`，不能使这一条件成为原子保护。

`trigger_with` 仅在提交成功后调用一次回调，自转换也不例外，回调可以重入 machine。
回调 panic 会向上传播，状态不会回滚。
并发回调没有全局顺序，回调中重新读取状态还可能看到后续提交；记录审计时应使用回调参数中的 `old` 和 `new`。

### 图诊断

[API 文档中的 `GraphDiagnostics`](https://docs.rs/qubit-state-machine) 两个集合回答不同问题：`unreachable_states()` 列出从初态无法到达的已注册状态，`states_without_terminal_path()` 则列出无法到达显式终态的状态。下面用状态 `0` 表示运行中，`1` 表示已停止，`2` 表示尚未接入生命周期的维护状态；从 `0` 到 `1` 的转换使用事件 `0`。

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

图诊断只读取规则，不会改变任何运行中的 cell；报告也不会自动拒绝成功构建的状态机。若批处理应用要求每个状态都可达且最终能够结束，可以在启动时将任一诊断结果视为错误。对于预期长期运行的持续服务，则可将无法到达终态的状态作为正常信息处理。

## 排障

转换失败时，`try_trigger_with` 不会调用回调；其 `false` 结果会合并业务拒绝和执行失败。
需要区分两者时，使用 `trigger_with` 并匹配详细错误。

- `build` 失败：确认初态已注册。Standard 和 Raw Fast 构建器采用最后一次初态设置。对于 Typed Fast，只有此前输入均通过成员校验时，最后一个合法初态才生效；后续合法设置不会清除首次输入错误，需要重新创建构建器才能恢复。终态没有出边，所有转换端点都已注册。
- 触发失败：先匹配详细错误，再判断是 CAS 冲突还是业务拒绝，以及是否适合重试。
- 延迟升高：检查同步重试延迟和竞争情况，使用有界策略并基于实际负载测量，不要无限增加重试次数。
- Fast 版本：确认所有编码都在声明的状态/事件范围内；强类型 Fast 版本还要确认 `code()` 与
  `DenseCode::VALUES` 中的索引一致。

## 限制与最佳实践

`build` 后规则不可变，但每个任务仍需独立的状态单元。CAS 只负责原子提交状态；结果投递、hook 顺序和业务负载的同步
由调用方负责。executor 的终态标记可能早于结果发布。若 monitor 要联合保护队列、计数和生命周期，
应让这些状态保持在同一协调域内，不要拆成互不关联的独立状态单元。同步触发路径不提供异步执行
或外部事务协调。本库适合有限状态转换，不是完整工作流引擎。

## 延伸阅读

- [README](../README.zh_CN.md)
- [English user guide](user_guide.md)
- [API 文档](https://docs.rs/qubit-state-machine)
