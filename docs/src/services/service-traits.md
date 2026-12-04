# Service Traits: ReadOnlyService and Service

The service abstraction is defined in `src/services/mod.rs`. It provides a standard interface for all backend services.

## UI-agnostic services (`ashell-services`)

Services are being moved to the `ashell-services` workspace crate (`crates/ashell-services/`), which does not depend on iced or any other UI toolkit. The crate imposes no service trait: the traits on this page are iced glue and stay in ashell. Each crate service is a plain API built on `futures` types, typically:

- plain data types (`PartialEq`, with a `Default` or a `None` in the stream for the unavailable state) so reactive UIs can diff them;
- a cloneable **handle** holding the connection;
- a **command** enum and an `execute(command)` method on the handle, which owns the command semantics (e.g. what toggling means, how long discovery lasts);
- an **updates** stream that yields the current state as soon as it is subscribed, then a fresh snapshot on every change. It is the single source of truth: commands return only success or failure, and their effect arrives through the stream.

```rust
let bluetooth = Bluetooth::connect().await?;
let mut updates = pin!(bluetooth.updates());
let initial = updates.next().await;
bluetooth.execute(BluetoothCommand::Toggle).await?;
```

ashell wraps each of them in a small module under `src/services/` (e.g. `src/services/bluetooth.rs`) that implements `ReadOnlyService`/`Service`: `subscribe` connects, sends `Init` with the handle and the first snapshot, then forwards the rest of the stream as `Update`s; `command` runs `execute` and produces no message. Other UIs write their own glue on the same API.

A snapshot stays cheap even when the state is large: the notifications daemon keeps each notification behind an `Arc`, so a snapshot copies one pointer per notification whatever its icon weighs, and the stream is a `watch` channel, so a consumer that falls behind gets the latest snapshot instead of a backlog. Its consumer tells what arrived, was replaced or closed by comparing the `(id, revision)` pairs of two snapshots.

Each service sits behind a cargo feature of the same name, so consumers only compile the services, and pull in the system dependencies, they need. The crate has no default features.

Currently migrated: airplane mode (`airplane` feature), audio (`audio` feature), Bluetooth (`bluetooth` feature), brightness (`brightness` feature), idle inhibitor (`idle_inhibitor` feature), logind (`logind` feature), network (`network` feature), notifications (`notifications` feature), privacy (`privacy` feature), updates (`updates` feature) and UPower (`upower` feature); keyboard locks (`keyboard_locks` feature) was written there from the start. Shared helpers that are not services live in plain modules, e.g. `rfkill` (the kernel rfkill interface: the switch table as a stream or read once, soft-block writes, and a sysfs soft-block read for when `/dev/rfkill` is root-only; airplane mode and Bluetooth both follow the stream), `throttle` (a stream rate limiter) and `xdg_icons` (icon lookup by name). The plumbing the services share is private to the crate, so a new service reuses it instead of copying it: `stream` (`channel`, which runs the task behind an updates stream, and `send`, which skips a snapshot equal to the last one sent), `bus` (`has_owner` and `owner_watch` for bus-name ownership, and `properties_changed` with `changes_any` for one `PropertiesChanged` subscription covering every object of a daemon, filtered to the properties the service shows, or `interface_properties_changed` for those of some interfaces only, which the bus then filters) and `retry` (`RETRY_DELAY`, and `failed`, which warns about the first of a run of failures and logs the retries at debug level). The optional `serde` feature derives `Deserialize` on types that appear in configuration, such as `upower::PeripheralDeviceKind`.

## ServiceEvent

All services communicate through a common event enum:

```rust
#[derive(Debug, Clone)]
pub enum ServiceEvent<S: ReadOnlyService> {
    Init(S),                    // Service initialized, here's the initial state
    Update(S::UpdateEvent),     // Incremental update
    Error(S::Error),            // Something went wrong
}
```

- **`Init(S)`**: Sent when the service becomes available. Contains the full initial state. A service that can go away (e.g. brightness, when the backlight device is removed) sends an `Update` with its unavailable state, and `Init` again when it comes back.
- **`Update(S::UpdateEvent)`**: Sent whenever the service state changes. Contains only the change delta.
- **`Error(S::Error)`**: Sent when the service encounters an error.

## ReadOnlyService

For services that only produce events (no commands):

```rust
pub trait ReadOnlyService: Sized {
    type UpdateEvent;
    type Error: Clone;

    fn update(&mut self, event: Self::UpdateEvent);
    fn subscribe() -> Subscription<ServiceEvent<Self>>;
}
```

- **`update()`**: Applies an incremental update to the service state. Called by the module when it receives a `ServiceEvent::Update`.
- **`subscribe()`**: Returns an iced `Subscription` that produces `ServiceEvent<Self>`. This is the event source.

## Service

For services that accept commands (bidirectional):

```rust
pub trait Service: ReadOnlyService {
    type Command;

    fn command(&mut self, command: Self::Command) -> Task<ServiceEvent<Self>>;
}
```

- **`command()`**: Executes a command and returns a `Task` that may produce a `ServiceEvent`.

Examples of commands:
- `AudioCommand::SinkVolume(volume)`
- `CompositorCommand::FocusWorkspace(id)`
- `BluetoothCommand::ConnectDevice(device_path)`

## Subscription Pattern

Services implement `subscribe()` using iced's `channel` primitive:

```rust
fn subscribe() -> Subscription<ServiceEvent<Self>> {
    Subscription::run_with(TypeId::of::<Self>(), |_| {  // Ensures single instance
        channel(CAPACITY, async move |mut output| {
            // 1. Initialize the service
            let service = MyService::init().await;
            output.send(ServiceEvent::Init(service)).await;

            // 2. Listen for changes in a loop
            loop {
                let event = wait_for_change().await;
                output.send(ServiceEvent::Update(event)).await;
            }
        })
    })
}
```

Key details:

- **`TypeId::of::<Self>()`**: Each service type gets exactly one subscription instance. If multiple modules subscribe to the same service, they share the same event stream.
- **`channel(capacity, ...)`**: Creates a bounded channel that bridges the async service loop with iced's subscription system.
- The async closure runs for the lifetime of the subscription and continuously sends events.

## Usage in Modules

A module consumes a service like this:

```rust
// In the module's subscription:
fn subscription(&self) -> Subscription<Message> {
    MyService::subscribe().map(|event| Message::ServiceUpdate(event))
}

// In the module's update:
fn update(&mut self, message: Message) {
    match message {
        Message::ServiceUpdate(ServiceEvent::Init(service)) => {
            self.service = Some(service);
        }
        Message::ServiceUpdate(ServiceEvent::Update(event)) => {
            if let Some(service) = &mut self.service {
                service.update(event);
            }
        }
        Message::ServiceUpdate(ServiceEvent::Error(err)) => {
            log::error!("Service error: {err:?}");
        }
    }
}
```
