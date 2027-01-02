//! Live smoke client. Use --listen before the URL to follow a turn.
//! Use `notifications URL` to follow all sessions' notifications until Ctrl+C.

//! With --listen --permission allow|reject|ask, answer each request once.
//! session_subscribed.pending_permissions is authoritative through last_seq,
//! even after replay_gap. Older permission_requested / permission_resolved
//! pairs in the replay are transcript history, not new requests for approval.

use std::collections::{HashMap, HashSet};
use std::{env, io, sync::mpsc, thread};

use futures::{SinkExt, StreamExt};
use plintel_core::protocol::{
  ClientFrame, EventPayload, PROTOCOL_VERSION, PendingPermission, RequestPayload, ResponsePayload,
  ServerFrame,
};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), &'static str> {
  let mut args = env::args().skip(1);
  let usage =
    "Usage: ws_client [notifications | --listen [--permission allow|reject|ask]] URL [JSON ...]";
  let first = args.next().ok_or(usage)?;
  let notifications = first == "notifications";
  let listen = notifications || first == "--listen";
  let mut url = if listen {
    args.next().ok_or(usage)?
  } else {
    first
  };
  let mode = if listen && url == "--permission" {
    let mode = args.next().ok_or(usage)?;
    url = args.next().ok_or(usage)?;
    match mode.as_str() {
      "allow" => Some(Mode::Allow),
      "reject" => Some(Mode::Reject),
      "ask" => Some(Mode::Ask),
      _ => return Err(usage),
    }
  } else {
    None
  };
  let token = env::var("PLINTEL_TOKEN")
    .ok()
    .filter(|s| !s.is_empty())
    .ok_or("Missing PLINTEL_TOKEN")?;
  let mut request = url.into_client_request().map_err(|_| "Invalid URL")?;
  let mut header =
    HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| "Invalid token")?;
  header.set_sensitive(true);
  request.headers_mut().insert("Authorization", header);
  let (mut socket, _) = connect_async(request)
    .await
    .map_err(|_| "WebSocket connection failed")?;

  let defaults = [
    RequestPayload::Hello {
      protocol_version: PROTOCOL_VERSION,
      client_name: "ws_client".into(),
    },
    if notifications {
      RequestPayload::NotificationsSubscribe { after_seq: None }
    } else {
      RequestPayload::HostInfo
    },
    RequestPayload::ProjectsList,
    RequestPayload::AgentsList,
  ];
  let count = if notifications {
    2
  } else if listen {
    1
  } else {
    defaults.len()
  };
  let frames = defaults
    .into_iter()
    .take(count)
    .enumerate()
    .map(|(index, payload)| {
      serde_json::to_string(&ClientFrame::Request {
        id: (index + 1).to_string(),
        payload,
      })
      .map_err(|_| "Cannot encode request")
    });
  for frame in frames.chain(args.map(Ok)) {
    socket
      .send(Message::Text(frame?.into()))
      .await
      .map_err(|_| "Cannot send request")?;
    if listen {
      continue;
    }
    loop {
      match socket.next().await {
        Some(Ok(Message::Text(reply))) => {
          if !matches!(serde_json::from_str(&reply), Ok(ServerFrame::Event { .. })) {
            println!("{}", reply.replace(&token, "[redacted]"));
            break;
          }
        }
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
        _ => return Err("Expected a text reply"),
      }
    }
  }
  if listen {
    let (answers, mut replies) = tokio::sync::mpsc::unbounded_channel();
    let mut permissions = Permissions::new(mode, answers, &token)?;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
      let message = tokio::select! {
        _ = &mut interrupt => break,
        Some(answer) = replies.recv() => {
          let (key, option) = answer?;
          if permissions.resolved.contains(&key) {
            continue;
          }
          let (host_session_id, request_id) = key;
          let frame = ClientFrame::Request {
            id: format!("permission-{host_session_id}-{request_id}"),
            payload: RequestPayload::SessionRespondPermission {host_session_id, request_id, option},
          };
          let json = serde_json::to_string(&frame).map_err(|_| "Cannot encode answer")?;
          socket.send(Message::Text(json.into())).await.map_err(|_| "Cannot send answer")?;
          continue;
        }
        message = socket.next() => message,
      };
      match message {
        Some(Ok(Message::Text(reply))) => {
          println!("{}", reply.replace(&token, "[redacted]"));
          let frame = serde_json::from_str(&reply).map_err(|_| "Invalid server frame")?;
          if permissions.observe(frame)? {
            break;
          }
        }
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
        Some(Ok(Message::Close(_))) | None => return Ok(()),
        _ => return Err("Expected a text frame"),
      }
    }
  }
  socket
    .close(None)
    .await
    .map_err(|_| "Cannot close connection")
}

#[derive(Clone, Copy)]
enum Mode {
  Allow,
  Reject,
  Ask,
}

type Key = (String, u64);
type Answer = Result<(Key, Option<String>), &'static str>;
type Answers = tokio::sync::mpsc::UnboundedSender<Answer>;

struct Permissions {
  mode: Option<Mode>,
  replay_until: HashMap<String, u64>,
  seen: HashSet<Key>,
  resolved: HashSet<Key>,
  questions: Option<mpsc::Sender<(Key, PendingPermission)>>,
  answers: Answers,
}

impl Permissions {
  fn new(mode: Option<Mode>, answers: Answers, token: &str) -> Result<Self, &'static str> {
    let questions = if matches!(mode, Some(Mode::Ask)) {
      let (tx, rx) = mpsc::channel();
      let output = answers.clone();
      let secret = token.to_owned();
      // A detached OS thread can wait in read_line without delaying runtime shutdown.
      thread::Builder::new()
        .name("permission-input".into())
        .spawn(move || {
          for (key, request) in rx {
            if output.send(ask(key, request, &secret)).is_err() {
              break;
            }
          }
        })
        .map_err(|_| "Cannot start input thread")?;
      Some(tx)
    } else {
      None
    };
    Ok(Self {
      mode,
      questions,
      answers,
      replay_until: HashMap::new(),
      seen: HashSet::new(),
      resolved: HashSet::new(),
    })
  }

  // A historical turn end must not cut off replay before a pending request.
  fn observe(&mut self, frame: ServerFrame) -> Result<bool, &'static str> {
    match frame {
      ServerFrame::Response {
        payload:
          Some(ResponsePayload::SessionSubscribed {
            host_session_id,
            last_seq,
            pending_permissions,
          }),
        ..
      } => {
        self.replay_until.insert(host_session_id.clone(), last_seq);
        for permission in pending_permissions {
          self.request(host_session_id.clone(), permission)?;
        }
      }
      ServerFrame::Event {
        host_session_id: Some(id),
        seq,
        payload,
      } => {
        let live = seq > self.replay_until.get(&id).copied().unwrap_or_default();
        match payload {
          EventPayload::Exited { .. } => return Ok(true),
          EventPayload::TurnEnded { .. } if live => return Ok(true),
          EventPayload::PermissionResolved { request_id, .. } => {
            self.resolved.insert((id, request_id));
          }
          EventPayload::PermissionRequested {
            request_id,
            tool_call_id,
            title,
            options,
            diffs,
          } if live => {
            self.request(
              id,
              PendingPermission {
                request_id,
                tool_call_id,
                title,
                options,
                diffs,
              },
            )?;
          }
          _ => {}
        }
      }
      _ => {}
    }
    Ok(false)
  }

  fn request(&mut self, id: String, request: PendingPermission) -> Result<(), &'static str> {
    let key = (id, request.request_id);
    if self.resolved.contains(&key) || !self.seen.insert(key.clone()) {
      return Ok(());
    }
    let (kind, missing) = match self.mode {
      None => return Ok(()),
      Some(Mode::Ask) => {
        return self
          .questions
          .as_ref()
          .ok_or("Missing input thread")?
          .send((key, request))
          .map_err(|_| "Cannot ask for permission");
      }
      Some(Mode::Allow) => ("allow_once", "Agent did not offer allow_once"),
      Some(Mode::Reject) => ("reject_once", "Agent did not offer reject_once"),
    };
    let selected = request
      .options
      .into_iter()
      .find(|option| option.kind == kind)
      .ok_or(missing)?;
    self
      .answers
      .send(Ok((key, Some(selected.option_id))))
      .map_err(|_| "Cannot queue answer")
  }
}

fn ask(key: Key, request: PendingPermission, token: &str) -> Answer {
  let details = serde_json::to_string_pretty(&request).map_err(|_| "Cannot display permission")?;
  eprintln!("{}", details.replace(token, "[redacted]"));
  loop {
    eprintln!("Enter an option id, or press Enter to decline.");
    let mut input = String::new();
    io::stdin()
      .read_line(&mut input)
      .map_err(|_| "Cannot read permission answer")?;
    let id = input.trim();
    if id.is_empty() {
      return Ok((key, None));
    }
    if request.options.iter().any(|option| option.option_id == id) {
      return Ok((key, Some(id.to_owned())));
    }
    eprintln!("Unknown option id.");
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use plintel_core::protocol::PermissionOptionInfo;

  fn permission(request_id: u64, kinds: &[&str]) -> PendingPermission {
    PendingPermission {
      request_id,
      tool_call_id: "write".into(),
      title: "Edit".into(),
      options: kinds
        .iter()
        .enumerate()
        .map(|(n, kind)| PermissionOptionInfo {
          option_id: n.to_string(),
          name: kind.to_string(),
          kind: kind.to_string(),
        })
        .collect(),
      diffs: vec![],
    }
  }

  fn requested(seq: u64, request_id: u64) -> ServerFrame {
    ServerFrame::Event {
      host_session_id: Some("host".into()),
      seq,
      payload: EventPayload::PermissionRequested {
        request_id,
        tool_call_id: "write".into(),
        title: "Edit".into(),
        options: permission(request_id, &["allow_always", "allow_once"]).options,
        diffs: vec![],
      },
    }
  }

  #[test]
  fn snapshot_overrides_replay_and_live_requests_are_answered_once() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut permissions = Permissions::new(Some(Mode::Allow), tx, "secret").unwrap();
    let snapshot = ServerFrame::Response {
      id: "sub".into(),
      ok: true,
      error: None,
      payload: Some(ResponsePayload::SessionSubscribed {
        host_session_id: "host".into(),
        last_seq: 5,
        pending_permissions: vec![permission(1, &["allow_always", "allow_once"])],
      }),
    };
    permissions.observe(snapshot.clone()).unwrap();
    permissions.observe(requested(1, 0)).unwrap();
    permissions.observe(requested(5, 1)).unwrap();
    permissions.observe(snapshot).unwrap();
    permissions.observe(requested(6, 2)).unwrap();
    permissions.observe(requested(6, 2)).unwrap();
    for id in [1, 2] {
      assert_eq!(
        rx.try_recv().unwrap().unwrap(),
        (("host".into(), id), Some("1".into()))
      );
    }
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn automatic_answers_never_choose_always() {
    for mode in [Mode::Allow, Mode::Reject] {
      let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
      let mut permissions = Permissions::new(Some(mode), tx, "secret").unwrap();
      assert!(
        permissions
          .request(
            "host".into(),
            permission(0, &["allow_always", "reject_always"])
          )
          .is_err()
      );
      assert!(rx.try_recv().is_err());
      permissions
        .request("host".into(), permission(1, &["reject_once", "allow_once"]))
        .unwrap();
      let selected = if matches!(mode, Mode::Allow) {
        "1"
      } else {
        "0"
      };
      assert_eq!(rx.try_recv().unwrap().unwrap().1.as_deref(), Some(selected));
    }
  }
}
