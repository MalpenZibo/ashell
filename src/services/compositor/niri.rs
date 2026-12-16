use super::types::{
    ActiveWindow, ActiveWindowNiri, CompositorCommand, CompositorEvent, CompositorMonitor,
    CompositorService, CompositorState, CompositorWindow, CompositorWorkspace,
};
use crate::services::ServiceEvent;
use anyhow::{Context, Result, anyhow};
use itertools::Itertools;
use niri_ipc::{
    Action, Event, Reply, Request, Response, WorkspaceReferenceArg,
    state::{EventStreamState, EventStreamStatePart},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env,
    os::unix::net::UnixStream as StdUnixStream,
};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::broadcast,
};

pub async fn execute_command(cmd: CompositorCommand) -> Result<()> {
    let mut stream = connect().await?;

    let action = match cmd {
        CompositorCommand::FocusWorkspace(id) => match u64::try_from(id) {
            Ok(id) => Action::FocusWorkspace {
                reference: WorkspaceReferenceArg::Id(id),
            },
            Err(_) => {
                return Err(anyhow!(
                    "Workspace ID {} is out of range for Niri backend",
                    id
                ));
            }
        },
        CompositorCommand::FocusNamedWorkspace(_)
        | CompositorCommand::ToggleSpecialWorkspace(_) => {
            return Err(anyhow!("Special workspaces not supported in Niri backend"));
        }
        CompositorCommand::NextLayout => Action::SwitchLayout {
            layout: niri_ipc::LayoutSwitchTarget::Next,
        },
        CompositorCommand::CustomDispatch(action, _args) => {
            return Err(anyhow!("Unknown custom dispatch: {action}"));
        }

        CompositorCommand::FocusAppWindow { pid, apps, title } => Action::FocusWindow {
            id: app_window_id(pid, &apps, title.as_deref()).await?,
        },
    };

    send_command_request(&mut stream, Request::Action(action)).await?;
    Ok(())
}

pub fn is_available() -> bool {
    env::var_os("NIRI_SOCKET")
        .or_else(|| env::var_os("NIRI_SOCKET_PATH"))
        .is_some()
}

pub async fn run_listener(tx: &broadcast::Sender<ServiceEvent<CompositorService>>) -> Result<()> {
    // 1. Init
    let mut stream = connect().await?;

    // 2. Send the EventStream request
    let request_json = serde_json::to_string(&Request::EventStream)? + "\n";
    stream.write_all(request_json.as_bytes()).await?;
    stream.flush().await?;

    // 3. Create ONE BufReader for the lifetime of this connection
    let mut reader = BufReader::new(stream);

    // 4. Read the Handled response
    let mut line = String::new();
    super::read_line_capped(&mut reader, &mut line).await?;

    let reply: Reply = serde_json::from_str(&line).context("Failed to parse handshake")?;
    if let Err(e) = reply {
        return Err(anyhow!("Niri refused EventStream: {}", e));
    }

    // 5. Shutdown write half
    let _ = reader.get_mut().shutdown().await;

    let mut internal_state = EventStreamState::default();
    let mut outputs = query_outputs().await;

    // 6. Loop forever using the SAME reader
    loop {
        line.clear();
        let bytes_read = super::read_line_capped(&mut reader, &mut line).await?;
        if bytes_read == 0 {
            log::warn!("Niri event stream ended (EOF); the listener will be restarted");
            break; // EOF
        }

        let event: Event = match serde_json::from_str(&line) {
            Ok(ev) => ev,
            Err(e) => {
                // This can happen a lot if the installed niri version and the IPC are out of sync
                // From niri's wiki:
                // The JSON output should remain stable, as in:
                // - existing fields and enum variants should not be renamed
                // - non-optional existing fields should not be removed
                // However, new fields and enum variants will be added, so you should handle unknown fields or variants gracefully where reasonable.
                log::debug!(
                    "Failed to parse Niri event (this is caused by niri's IPC not being version bound) -> {:?}",
                    e
                );
                continue;
            }
        };

        // Checked before applying, against the tile sizes known so far.
        let refresh_outputs = outputs_may_have_changed(&event, &internal_state);

        // Apply to internal Niri state tracker
        internal_state.apply(event);

        if refresh_outputs {
            outputs = query_outputs().await;
        }

        // Map to generic Ashell state
        let state = map_state(&internal_state, &outputs);

        // Emit Update
        let _ = tx.send(ServiceEvent::Update(CompositorEvent::StateChanged(
            Box::new(state),
        )));
    }

    Ok(())
}

/// Whether `event` may follow a change to the outputs' layout or logical
/// sizes, given the state before it's applied. niri has no output event, so
/// this goes by what an output change brings along:
/// - hotplug moves workspaces between outputs (`WorkspacesChanged`), also
///   when a different monitor comes back on the same connector;
/// - moving an output, or changing its mode, scale or transform, in the
///   config reloads it (`ConfigLoaded`);
/// - a change at runtime (`niri msg output`) resizes the tiles on that output
///   (`WindowLayoutsChanged` with a new tile size). Scrolling only moves tiles,
///   so it doesn't count.
fn outputs_may_have_changed(event: &Event, state: &EventStreamState) -> bool {
    match event {
        Event::WorkspacesChanged { .. } | Event::ConfigLoaded { .. } => true,
        Event::WindowLayoutsChanged { changes } => changes.iter().any(|(id, layout)| {
            state
                .windows
                .windows
                .get(id)
                .is_some_and(|w| w.layout.tile_size != layout.tile_size)
        }),
        _ => false,
    }
}

async fn connect() -> Result<UnixStream> {
    let socket_path = env::var_os("NIRI_SOCKET")
        .or_else(|| env::var_os("NIRI_SOCKET_PATH"))
        .ok_or_else(|| anyhow!("NIRI_SOCKET or NIRI_SOCKET_PATH environment variable not set"))?;

    let std_stream = StdUnixStream::connect(socket_path)?;
    std_stream.set_nonblocking(true)?;
    UnixStream::from_std(std_stream).context("Failed to convert stream")
}

async fn send_command_request(stream: &mut UnixStream, request: Request) -> Result<()> {
    send_request(stream, request).await.map(|_| ())
}

async fn send_request(stream: &mut UnixStream, request: Request) -> Result<Response> {
    let mut json = serde_json::to_string(&request)?;
    json.push('\n');
    stream.write_all(json.as_bytes()).await?;
    stream.flush().await?;

    let mut reader = BufReader::new(stream);
    let mut response_line = String::new();
    super::read_line_capped(&mut reader, &mut response_line).await?;

    let reply: Reply = serde_json::from_str(&response_line)?;
    reply.map_err(|e| anyhow!("Niri error: {}", e))
}

async fn app_window_id(pid: Option<u32>, apps: &[String], title: Option<&str>) -> Result<u64> {
    let mut stream = connect().await?;

    let Response::Windows(windows) = send_request(&mut stream, Request::Windows).await? else {
        return Err(anyhow!("Unexpected reply to a Niri windows request"));
    };

    // XWayland windows report xwayland-satellite's pid, so fall back to the app
    // id when no window has the player's pid.
    let by_pid: Vec<_> = windows
        .iter()
        .filter(|w| {
            w.pid
                .zip(pid)
                .is_some_and(|(w, p)| i64::from(w) == i64::from(p))
        })
        .collect();
    let candidates = if by_pid.is_empty() {
        windows
            .iter()
            .filter(|w| super::app_matches(w.app_id.as_deref(), apps))
            .collect()
    } else {
        by_pid
    };

    // Prefer the window whose title shows the media, then the focused one (none
    // usually is while ashell's menu is open), then the most recently focused;
    // windows never focused sort last.
    candidates
        .into_iter()
        .max_by_key(|w| {
            (
                super::title_matches(w.title.as_deref(), title),
                w.is_focused,
                w.focus_timestamp.map(|t| (t.secs, t.nanos)),
            )
        })
        .map(|w| w.id)
        .ok_or_else(|| anyhow!("No window found for pid {pid:?} or apps {apps:?}"))
}

/// What ashell reads from niri's outputs, which aren't part of the event
/// stream.
#[derive(Debug, Default)]
struct OutputLayout {
    /// Output names in the order niri lays them out.
    order: Vec<String>,
    /// Logical size of every output with a mode, by name.
    sizes: HashMap<String, (u32, u32)>,
}

/// The outputs' layout, empty if the request fails.
async fn query_outputs() -> OutputLayout {
    let outputs = async {
        let mut stream = connect().await?;
        match send_request(&mut stream, Request::Outputs).await? {
            Response::Outputs(outputs) => Ok(outputs),
            _ => Err(anyhow!("Unexpected reply to a Niri outputs request")),
        }
    }
    .await;

    match outputs {
        Ok(outputs) => OutputLayout {
            order: order_outputs(
                outputs
                    .values()
                    .map(|o| (o.name.clone(), o.logical.map(|l| (l.x, l.y)))),
            ),
            sizes: outputs
                .into_iter()
                .filter_map(|(name, o)| o.logical.map(|l| (name, (l.width, l.height))))
                .collect(),
        },
        Err(e) => {
            log::warn!("Failed to read Niri outputs, ordering them by name: {e}");
            OutputLayout::default()
        }
    }
}

/// Orders outputs left to right by their logical position, then top to bottom
/// for outputs at the same x. Disabled outputs have no position and go last.
fn order_outputs(outputs: impl Iterator<Item = (String, Option<(i32, i32)>)>) -> Vec<String> {
    outputs
        .sorted_by(|(a_name, a_pos), (b_name, b_pos)| {
            a_pos
                .is_none()
                .cmp(&b_pos.is_none())
                .then(a_pos.cmp(b_pos))
                .then(a_name.cmp(b_name))
        })
        .map(|(name, _)| name)
        .collect()
}

/// The `(workspace id, column index)` of every tabbed column, from tiled
/// windows given as `(workspace id, column index, tile height)`.
///
/// niri doesn't report a column's display mode over IPC, but gives every tab
/// of a tabbed column the full column height. So two or more tabs add up to
/// more than the output's logical height, while a normal column's stacked
/// tiles always fit on it. Without the output height nothing is detected.
fn tabbed_columns(
    tiles: impl IntoIterator<Item = (u64, usize, f64)>,
    output_height: impl Fn(u64) -> Option<f64>,
) -> HashSet<(u64, usize)> {
    let mut columns: HashMap<(u64, usize), (usize, f64)> = HashMap::new();
    for (ws_id, col, h) in tiles {
        let (count, sum) = columns.entry((ws_id, col)).or_default();
        *count += 1;
        *sum += h;
    }
    columns
        .into_iter()
        .filter(|&((ws_id, _), (count, sum))| {
            count > 1 && output_height(ws_id).is_some_and(|out_h| sum > out_h)
        })
        .map(|(key, _)| key)
        .collect()
}

/// The top-left of a workspace's view onto its scrolling layout, in the
/// minimap's workspace-layout space: columns laid side by side, each as wide
/// as its widest tile, column 1 at x = 0, every column's top tile at y = 0.
/// Tiled windows are given as `(column index, row, tile width, position
/// within the view)`.
///
/// niri reports a tiled window's position within the view only while the
/// window is on screen, so one visible window anchors the view: its column's
/// x minus its x in the view, and minus its y in the view, which counts the
/// outer gap and any bar's exclusive zone above the columns. The leftmost
/// visible column is used, and in it the topmost tile that reports a
/// position (the top of the column: niri doesn't scroll columns
/// vertically). The minimap leaves out the gaps niri puts between columns,
/// so the anchor is exact and the error grows only to its right. An empty
/// layout has its view at the origin. `None` when no tiled window reports a
/// position, as with niri releases that predate niri-wm/niri#4711.
fn scrolling_view_point(
    tiles: impl IntoIterator<Item = (usize, usize, f64, Option<(f64, f64)>)>,
) -> Option<(f64, f64)> {
    // Per column: the widest tile, and the topmost tile reporting a position.
    type Column = (f64, Option<(usize, (f64, f64))>);
    let mut columns: BTreeMap<usize, Column> = BTreeMap::new();
    for (col, row, width, pos) in tiles {
        let (w, top) = columns.entry(col).or_default();
        *w = w.max(width);
        if let Some(pos) = pos
            && top.is_none_or(|(top_row, _)| row < top_row)
        {
            *top = Some((row, pos));
        }
    }
    if columns.is_empty() {
        return Some((0.0, 0.0));
    }
    let mut col_x = 0.0;
    for (w, top) in columns.into_values() {
        if let Some((_, (x, y))) = top {
            return Some((col_x - x, -y));
        }
        col_x += w;
    }
    None
}

fn map_state(niri: &EventStreamState, outputs: &OutputLayout) -> CompositorState {
    let output_to_active_ws: HashMap<_, _> = niri
        .workspaces
        .workspaces
        .values()
        .filter_map(|ws| {
            if let Some(out) = &ws.output
                && ws.is_active
            {
                Some((out.clone(), ws.id as i32))
            } else {
                None
            }
        })
        .collect();

    // Outputs in layout order, then any the last outputs request did not
    // report, by name.
    let outputs_sorted = output_to_active_ws
        .keys()
        .sorted_by_key(|name| {
            (
                outputs
                    .order
                    .iter()
                    .position(|o| o == *name)
                    .unwrap_or(usize::MAX),
                *name,
            )
        })
        .collect::<Vec<_>>();
    let output_rank = |output: Option<&String>| {
        output
            .and_then(|o| outputs_sorted.iter().position(|known| *known == o))
            .unwrap_or(usize::MAX)
    };

    let collect_classes = super::should_collect_window_classes();

    // Collect window classes per workspace. Niri's idx restarts on every
    // output, so they are keyed by id.
    let mut workspace_classes: HashMap<u64, Vec<String>> = HashMap::new();
    if collect_classes {
        for win in niri.windows.windows.values() {
            if let Some(ws_id) = win.workspace_id
                && let Some(ws) = niri.workspaces.workspaces.get(&ws_id)
                && let Some(app_id) = &win.app_id
            {
                workspace_classes
                    .entry(ws.id)
                    .or_default()
                    .push(app_id.clone());
            }
        }
    }

    let mut workspaces: Vec<CompositorWorkspace> = niri
        .workspaces
        .workspaces
        .values()
        .sorted_by_key(|w| (output_rank(w.output.as_ref()), w.idx))
        .enumerate()
        .map(|(position, w)| {
            CompositorWorkspace {
                id: w.id as i32,
                // Niri's idx restarts on every output, so the index is the
                // position across all outputs in layout order.
                index: position as i32 + 1,
                name: w.name.clone().unwrap_or_else(|| w.idx.to_string()),
                monitor: w.output.clone().unwrap_or_default(),
                // niri does not have an output index
                monitor_id: w.output.as_ref().map(|wo| {
                    outputs_sorted
                        .iter()
                        .position(|o| *o == wo)
                        .map_or(-1, |i| i as i32) as i128
                }),
                windows: 0,
                is_special: false,
                has_urgent: w.is_urgent,
                window_classes: if collect_classes {
                    workspace_classes.remove(&w.id).unwrap_or_default()
                } else {
                    Vec::new()
                },
            }
        })
        .collect();

    // Calculate window counts; also propagate per-window urgency to workspaces
    // since older niri versions may only emit window-level urgency events.
    for win in niri.windows.windows.values() {
        if let Some(ws_id) = win.workspace_id {
            // Resolve Niri Workspace ID (u64) -> Visual Index (u8) -> Generic ID (i32)
            if let Some(ws) = niri.workspaces.workspaces.get(&ws_id)
                && let Some(generic_ws) = workspaces.iter_mut().find(|w| w.id == ws.id as i32)
            {
                generic_ws.windows += 1;
                if win.is_urgent {
                    generic_ws.has_urgent = true;
                }
            }
        }
    }

    // Scrolling view position of every workspace, in the minimap's
    // workspace-layout space (column 1 at x = 0).
    let view_points: HashMap<u64, Option<(f64, f64)>> = niri
        .workspaces
        .workspaces
        .keys()
        .map(|&wid| {
            let tiles = niri.windows.windows.values().filter_map(|w| {
                let (col, row) = w.layout.pos_in_scrolling_layout?;
                (w.workspace_id == Some(wid)).then_some((
                    col,
                    row,
                    w.layout.tile_size.0,
                    w.layout.tile_pos_in_workspace_view,
                ))
            });
            (wid, scrolling_view_point(tiles))
        })
        .collect();

    let monitors: Vec<CompositorMonitor> = outputs_sorted
        .iter()
        .enumerate()
        .map(|(i, name)| CompositorMonitor {
            id: i as i128,
            name: (*name).clone(),
            focused: false,
            active_workspace_id: output_to_active_ws.get(*name).copied().unwrap_or(-1),
            active_workspace_name: String::new(),
            special_workspace_name: String::new(),
            logical_size: outputs.sizes.get(*name).copied(),
            // The output's view point is its active workspace's.
            view_point: output_to_active_ws
                .get(*name)
                .and_then(|&wid| view_points.get(&(wid as u64)).copied().flatten())
                .map(|(x, y)| (x as f32, y as f32)),
        })
        .collect();

    let focused_workspace_id = niri
        .workspaces
        .workspaces
        .values()
        .find(|w| w.is_focused)
        .map(|w| w.id as i32);
    let active_workspace_ids = focused_workspace_id.into_iter().collect();

    let active_window = niri
        .windows
        .windows
        .values()
        .find(|w| w.is_focused)
        .map(|w| {
            ActiveWindow::Niri(ActiveWindowNiri {
                title: w.title.clone().unwrap_or_default(),
                class: w.app_id.clone().unwrap_or_default(),
                address: w.id.to_string(),
            })
        });

    // Column of a tiled window: (workspace id, column index).
    let column_of = |w: &niri_ipc::Window| {
        w.workspace_id
            .zip(w.layout.pos_in_scrolling_layout)
            .map(|(wid, (col, _))| (wid, col))
    };
    let tabbed = tabbed_columns(
        niri.windows
            .windows
            .values()
            .filter_map(|w| column_of(w).map(|(wid, col)| (wid, col, w.layout.tile_size.1))),
        |wid| {
            let output = niri.workspaces.workspaces.get(&wid)?.output.as_ref()?;
            outputs.sizes.get(output).map(|&(_, h)| h as f64)
        },
    );

    let windows: Vec<CompositorWindow> = niri
        .windows
        .windows
        .values()
        // niri doesn't report the stacking order: focusing a window raises it,
        // so the most recently focused one is taken to be on top.
        .sorted_by_key(|w| {
            let focus = w.focus_timestamp.map(|t| (t.secs, t.nanos));
            (w.is_focused, focus)
        })
        .map(|w| {
            // A tabbed column is a single slot holding every window as a tab,
            // in niri's tile order.
            let is_tab = column_of(w).is_some_and(|key| tabbed.contains(&key));
            let (tile_position, tab_index) = match w.layout.pos_in_scrolling_layout {
                Some((c, r)) if is_tab => (Some((c as u32, 1)), Some(r as u32 - 1)),
                pos => (pos.map(|(c, r)| (c as u32, r as u32)), None),
            };
            CompositorWindow {
                id: w.id,
                workspace_id: w.workspace_id.map(|wid| wid as i32),
                is_focused: w.is_focused,
                is_floating: w.is_floating,
                is_urgent: w.is_urgent,
                tile_position,
                tab_index,
                tile_width: w.layout.tile_size.0 as f32,
                tile_height: w.layout.tile_size.1 as f32,
                floating_pos: if w.is_floating {
                    w.layout.tile_pos_in_workspace_view.and_then(|(tx, ty)| {
                        w.workspace_id
                            .and_then(|wid| view_points.get(&wid).copied().flatten())
                            .map(|(vx, vy)| ((tx + vx) as f32, (ty + vy) as f32))
                    })
                } else {
                    None
                },
            }
        })
        .collect();

    let keyboard_layout = niri.keyboard_layouts.keyboard_layouts.as_ref().map_or_else(
        || "Unknown".to_string(),
        |k| {
            k.names
                .get(k.current_idx as usize)
                .cloned()
                .unwrap_or_else(|| "Unknown".to_string())
        },
    );

    CompositorState {
        workspaces,
        monitors,
        active_workspace_ids,
        focused_workspace_id,
        active_window,
        windows,
        keyboard_layout,
        submap: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use niri_ipc::{Window, WindowLayout};

    fn ws(id: u64, idx: u8, name: Option<&str>, output: &str, active: bool) -> niri_ipc::Workspace {
        niri_ipc::Workspace {
            id,
            idx,
            name: name.map(str::to_owned),
            output: Some(output.to_owned()),
            is_urgent: false,
            is_active: active,
            is_focused: false,
            active_window_id: None,
        }
    }

    fn state(workspaces: Vec<niri_ipc::Workspace>) -> EventStreamState {
        let mut state = EventStreamState::default();
        state.apply(Event::WorkspacesChanged { workspaces });
        state
    }

    fn labels(state: &CompositorState) -> Vec<(i32, &str, &str)> {
        state
            .workspaces
            .iter()
            .sorted_by_key(|w| w.index)
            .map(|w| (w.index, w.name.as_str(), w.monitor.as_str()))
            .collect()
    }

    fn ordered(names: &[&str]) -> OutputLayout {
        OutputLayout {
            order: names.iter().map(|n| n.to_string()).collect(),
            ..OutputLayout::default()
        }
    }

    #[test]
    fn outputs_follow_the_layout() {
        let order = order_outputs(
            [
                ("DP-2".to_owned(), Some((0, 0))),
                ("HDMI-A-1".to_owned(), None),
                ("DP-1".to_owned(), Some((-1920, 0))),
                ("DP-3".to_owned(), Some((0, -1080))),
            ]
            .into_iter(),
        );
        assert_eq!(order, ["DP-1", "DP-3", "DP-2", "HDMI-A-1"]);
    }

    #[test]
    fn workspaces_group_by_output() {
        // Named 1-5 on the primary DP-2 and 6-9 on DP-1 to its left, each
        // output ending in niri's empty unnamed workspace.
        let mut workspaces = (1..=5)
            .map(|i| ws(i, i as u8, Some(&i.to_string()), "DP-2", i == 3))
            .chain((6..=9).map(|i| ws(i, i as u8 - 5, Some(&i.to_string()), "DP-1", i == 6)))
            .collect_vec();
        workspaces.push(ws(11, 6, None, "DP-2", false));
        workspaces.push(ws(23, 5, None, "DP-1", false));

        let mapped = map_state(&state(workspaces), &ordered(&["DP-1", "DP-2"]));
        assert_eq!(
            labels(&mapped),
            [
                (1, "6", "DP-1"),
                (2, "7", "DP-1"),
                (3, "8", "DP-1"),
                (4, "9", "DP-1"),
                (5, "5", "DP-1"),
                (6, "1", "DP-2"),
                (7, "2", "DP-2"),
                (8, "3", "DP-2"),
                (9, "4", "DP-2"),
                (10, "5", "DP-2"),
                (11, "6", "DP-2"),
            ]
        );
        assert_eq!(
            mapped
                .monitors
                .iter()
                .map(|m| m.name.as_str())
                .collect_vec(),
            ["DP-1", "DP-2"]
        );
    }

    #[test]
    fn unknown_outputs_sort_by_name_after_known_ones() {
        let workspaces = vec![
            ws(1, 1, Some("a"), "HDMI-A-1", true),
            ws(2, 1, Some("b"), "DP-1", true),
            ws(3, 1, Some("c"), "DP-2", true),
        ];
        let mapped = map_state(&state(workspaces), &ordered(&["DP-2"]));
        assert_eq!(
            labels(&mapped),
            [(1, "c", "DP-2"), (2, "b", "DP-1"), (3, "a", "HDMI-A-1")]
        );
    }

    fn window(id: u64, tile_size: (f64, f64), view_pos: Option<(f64, f64)>) -> Window {
        Window {
            id,
            title: None,
            app_id: None,
            pid: None,
            workspace_id: Some(1),
            is_focused: false,
            is_floating: false,
            is_urgent: false,
            layout: WindowLayout {
                pos_in_scrolling_layout: Some((1, 1)),
                tile_size,
                window_size: (0, 0),
                tile_pos_in_workspace_view: view_pos,
                window_offset_in_tile: (0.0, 0.0),
            },
            focus_timestamp: None,
        }
    }

    fn state_with(windows: Vec<Window>) -> EventStreamState {
        let mut state = EventStreamState::default();
        state.apply(Event::WindowsChanged { windows });
        state
    }

    #[test]
    fn hotplug_and_config_reload_refresh_outputs() {
        let state = EventStreamState::default();
        let hotplug = Event::WorkspacesChanged { workspaces: vec![] };
        let reload = Event::ConfigLoaded { failed: false };
        assert!(outputs_may_have_changed(&hotplug, &state));
        assert!(outputs_may_have_changed(&reload, &state));
    }

    #[test]
    fn resized_tiles_refresh_outputs() {
        let state = state_with(vec![window(1, (800.0, 1000.0), Some((0.0, 40.0)))]);
        let rescaled = Event::WindowLayoutsChanged {
            changes: vec![(1, window(1, (400.0, 500.0), Some((0.0, 40.0))).layout)],
        };
        assert!(outputs_may_have_changed(&rescaled, &state));
    }

    #[test]
    fn scrolling_does_not_refresh_outputs() {
        let state = state_with(vec![window(1, (800.0, 1000.0), Some((0.0, 40.0)))]);
        let scrolled = Event::WindowLayoutsChanged {
            changes: vec![(1, window(1, (800.0, 1000.0), Some((-200.0, 40.0))).layout)],
        };
        let unknown = Event::WindowLayoutsChanged {
            changes: vec![(2, window(2, (400.0, 500.0), None).layout)],
        };
        assert!(!outputs_may_have_changed(&scrolled, &state));
        assert!(!outputs_may_have_changed(&unknown, &state));
    }

    // Tile heights niri reports for a two-window column next to a one-window
    // column, normal and tabbed, on a 1080px-tall output.
    const OUTPUT_H: f64 = 1080.0;

    fn detect(tiles: &[(u64, usize, f64)], output_h: Option<f64>) -> HashSet<(u64, usize)> {
        tabbed_columns(tiles.iter().copied(), |_| output_h)
    }

    #[test]
    fn tabbed_column_detected_by_height() {
        let tabbed = [(1, 1, 1041.0), (1, 1, 1041.0), (1, 2, 1041.0)];
        assert_eq!(detect(&tabbed, Some(OUTPUT_H)), HashSet::from([(1, 1)]));
    }

    #[test]
    fn normal_column_not_detected() {
        let normal = [(1, 1, 517.0), (1, 1, 516.0), (1, 2, 1041.0)];
        assert!(detect(&normal, Some(OUTPUT_H)).is_empty());
    }

    #[test]
    fn nothing_detected_without_output_height() {
        let tabbed = [(1, 1, 1041.0), (1, 1, 1041.0)];
        assert!(detect(&tabbed, None).is_empty());
    }

    #[test]
    fn columns_are_per_workspace() {
        // Column 1 on two workspaces: only the one whose tiles overflow is
        // tabbed.
        let tiles = [(1, 1, 1041.0), (1, 1, 1041.0), (2, 1, 517.0), (2, 1, 516.0)];
        assert_eq!(detect(&tiles, Some(OUTPUT_H)), HashSet::from([(1, 1)]));
    }

    #[test]
    fn view_anchored_on_leftmost_visible_column() {
        // Columns 1 and 2 scrolled off to the left; column 3 starts 20px into
        // the view, column 4 further right.
        let tiles = [
            (1, 1, 800.0, None),
            (2, 1, 600.0, None),
            (2, 2, 400.0, None),
            (3, 1, 500.0, Some((20.0, 12.0))),
            (4, 1, 500.0, Some((536.0, 12.0))),
        ];
        assert_eq!(scrolling_view_point(tiles), Some((1400.0 - 20.0, -12.0)));
    }

    #[test]
    fn view_left_of_first_column() {
        // Gap (and centering) space left of column 1 puts the view at a
        // negative x.
        let tiles = [(1, 1, 800.0, Some((16.0, 16.0)))];
        assert_eq!(scrolling_view_point(tiles), Some((-16.0, -16.0)));
    }

    #[test]
    fn view_starts_above_columns_by_bar_and_gap() {
        // A 42.4px top bar plus a 12px gap put the column tops at y = 54.4 in
        // the view, so the view starts that far above them. A lower tile
        // doesn't move the anchor, whatever order the tiles come in.
        let tiles = [
            (1, 2, 1000.0, Some((12.0, 600.0))),
            (1, 1, 1000.0, Some((12.0, 54.4))),
        ];
        assert_eq!(scrolling_view_point(tiles), Some((-12.0, -54.4)));
    }

    #[test]
    fn view_of_empty_layout_is_at_origin() {
        assert_eq!(scrolling_view_point([]), Some((0.0, 0.0)));
    }

    #[test]
    fn view_unknown_without_reported_positions() {
        assert_eq!(scrolling_view_point([(1, 1, 800.0, None)]), None);
    }
}
