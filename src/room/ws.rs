use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;

use super::actor::{CLOSED, JoinInfo};
use super::protocol::{ClientMsg, ServerMsg};
use crate::app::AppState;
use crate::db::q;
use crate::names::validate_name;
use crate::util::now_secs;

pub fn routes() -> Router<AppState> {
    Router::new().route("/ws/{token}", get(ws_handler))
}

/// First X-Forwarded-For / X-Real-IP entry (the app usually runs behind a reverse proxy), else the peer.
pub fn client_ip(headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
    let fwd = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .and_then(|v| v.trim().parse().ok());
    let real = headers.get("x-real-ip").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok());
    fwd.or(real).unwrap_or(peer.ip())
}

/// Logged-in Discord identity for a WebSocket request: (user id, display name, avatar hash).
pub type DiscordIdentity = (u64, String, Option<String>);

async fn ws_handler(
    State(st): State<AppState>,
    Path(token): Path<String>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let room = match st.db.call(move |c| q::room_by_token(c, &token)).await {
        Ok(Some(r)) => r,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => {
            tracing::error!("DB: {e:#}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let ip = client_ip(&headers, peer);
    if !st.join_allowed(ip) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    // The session cookie only counts when the page itself is ours (no cross-site WebSocket hijacking).
    let discord = if crate::auth::session::same_origin(&st.cfg, &headers) {
        crate::auth::session::discord_identity(&st, &headers).await
    } else {
        None
    };
    ws.max_message_size(64 * 1024).on_upgrade(move |socket| run_socket(st, room.id, socket, ip, discord))
}

fn valid_client_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

async fn send_and_close(mut socket: WebSocket, msg: ServerMsg) {
    if let Ok(json) = serde_json::to_string(&msg) {
        let _ = socket.send(Message::Text(json.into())).await;
    }
    let _ = socket.send(Message::Close(None)).await;
}

async fn run_socket(st: AppState, room_id: i64, mut socket: WebSocket, ip: IpAddr, discord: Option<DiscordIdentity>) {
    let hello = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(msg)) = socket.next().await {
            if let Message::Text(t) = msg {
                return serde_json::from_str::<ClientMsg>(t.as_str()).ok();
            }
        }
        None
    })
    .await;
    let Ok(Some(ClientMsg::Hello { name, client_id, tab_id })) = hello else {
        return send_and_close(socket, ServerMsg::Error { message: "Ungültige Anmeldung am Raum".into() }).await;
    };
    if !valid_client_id(&client_id) || tab_id.len() > 64 {
        return send_and_close(socket, ServerMsg::Error { message: "Ungültige Client-ID".into() }).await;
    }
    let (name, discord_info) = match discord {
        Some((uid, dname, avatar)) => (validate_name(&dname).unwrap_or_else(|_| "Discord-Nutzer".into()), Some((uid, avatar))),
        None => match validate_name(name.as_deref().unwrap_or("")) {
            Ok(n) => (n, None),
            Err(e) => return send_and_close(socket, ServerMsg::Error { message: e.to_string() }).await,
        },
    };
    let info = JoinInfo { name, client_id, tab_id, discord: discord_info, ip };
    let (out_tx, mut out_rx) = mpsc::channel::<ServerMsg>(256);
    let mut joined = None;
    for _ in 0..2 {
        let handle = match st.rooms.handle(room_id).await {
            Ok(h) => h,
            Err(_) => return send_and_close(socket, ServerMsg::Deleted).await,
        };
        match handle.join(info.clone(), out_tx.clone()).await {
            Ok(id) => {
                joined = Some((handle, id));
                break;
            }
            Err(e) if e == CLOSED => continue,
            Err(e) => return send_and_close(socket, ServerMsg::Error { message: e }).await,
        }
    }
    let Some((handle, member)) = joined else {
        return send_and_close(socket, ServerMsg::Error { message: CLOSED.into() }).await;
    };

    let (mut sink, mut stream) = socket.split();
    let mut writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let last = matches!(msg, ServerMsg::Kicked | ServerMsg::Deleted);
            let Ok(json) = serde_json::to_string(&msg) else { continue };
            if let Err(e) = sink.send(Message::Text(json.into())).await {
                tracing::debug!("WebSocket: Senden fehlgeschlagen: {e}");
                break;
            }
            if last {
                let _ = sink.send(Message::Close(None)).await;
                break;
            }
        }
    });
    loop {
        tokio::select! {
            _ = &mut writer => break,
            msg = stream.next() => match msg {
                Some(Ok(Message::Text(t))) => match serde_json::from_str::<ClientMsg>(t.as_str()) {
                    Ok(ClientMsg::Ping { c }) => {
                        let _ = out_tx.try_send(ServerMsg::Pong { c, s: now_secs() });
                    }
                    Ok(m) => handle.send(member, m).await,
                    Err(_) => {
                        let _ = out_tx.try_send(ServerMsg::Error { message: "Ungültige Nachricht".into() });
                    }
                },
                Some(Ok(Message::Close(f))) => {
                    tracing::debug!("WebSocket vom Browser geschlossen: {f:?}");
                    break;
                }
                None => break,
                Some(Err(e)) => {
                    tracing::debug!("WebSocket-Fehler: {e}");
                    break;
                }
                Some(Ok(_)) => {}
            },
        }
    }
    handle.leave(member).await;
    writer.abort();
}
