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
use crate::limits::Limit;
use crate::db::{RoomRow, q};
use crate::names::{shorten_name, validate_name};
use crate::util::now_secs;

pub fn routes() -> Router<AppState> {
    Router::new().route("/ws/{token}", get(ws_handler))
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
    let ip = st.client_ip(&headers, peer);
    if !st.limits.allow(Limit::Join, ip) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    // Cookies only count when the page itself is ours (no cross-site WebSocket hijacking).
    let ours = crate::auth::session::same_origin(&st.cfg, &headers);
    let (discord, room_only) = if ours { crate::auth::session::discord_identity(&st, &headers, room.id).await } else { (None, None) };
    let guest = if ours { crate::auth::session::guest_key(&headers) } else { None };
    ws.max_message_size(64 * 1024).on_upgrade(move |socket| async move {
        let _login = room_only.map(|id| crate::auth::session::RoomLogin::open(&st, id));
        run_socket(st, room, socket, ip, discord, guest).await
    })
}

const TOO_MANY_PASSWORDS: &str = "Zu viele falsche Passwörter. Warte ein paar Minuten.";

fn valid_client_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

async fn send_and_close(mut socket: WebSocket, msg: ServerMsg) {
    if let Ok(json) = serde_json::to_string(&msg) {
        let _ = socket.send(Message::Text(json.into())).await;
    }
    let _ = socket.send(Message::Close(None)).await;
}

/// Owners and the admin never need the room password.
pub(crate) fn skips_password(room: &RoomRow, discord: Option<u64>, guest: Option<&str>, admin: bool) -> bool {
    admin
        || discord.is_some_and(|d| d == room.owner_id && d != 0)
        || (room.owner_guest.is_some() && room.owner_guest.as_deref() == guest)
}

async fn run_socket(
    st: AppState,
    room: RoomRow,
    mut socket: WebSocket,
    ip: IpAddr,
    discord: Option<DiscordIdentity>,
    guest: Option<String>,
) {
    let room_id = room.id;
    let hello = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(msg)) = socket.next().await {
            if let Message::Text(t) = msg {
                return serde_json::from_str::<ClientMsg>(t.as_str()).ok();
            }
        }
        None
    })
    .await;
    let Ok(Some(ClientMsg::Hello { name, client_id, tab_id, password })) = hello else {
        return send_and_close(socket, ServerMsg::Error { message: "Ungültige Anmeldung am Raum".into() }).await;
    };
    if !valid_client_id(&client_id) || tab_id.len() > 64 {
        return send_and_close(socket, ServerMsg::Error { message: "Ungültige Client-ID".into() }).await;
    }
    let admin = discord.as_ref().is_some_and(|d| st.live.is_admin(d.0));
    if let Some(hash) = room.password_hash.clone()
        && !skips_password(&room, discord.as_ref().map(|d| d.0), guest.as_deref(), admin)
    {
        let Some(pw) = password.filter(|p| crate::password::valid(p)) else {
            return send_and_close(socket, ServerMsg::PasswordRequired { wrong: false }).await;
        };
        // counted before the slow check, so that parallel tries cannot slip through
        if !st.limits.allow(Limit::Password, ip) {
            return send_and_close(socket, ServerMsg::Error { message: TOO_MANY_PASSWORDS.into() }).await;
        }
        if !crate::password::verify(hash, pw).await {
            return send_and_close(socket, ServerMsg::PasswordRequired { wrong: true }).await;
        }
        st.limits.refund(Limit::Password, ip);
    }
    let (name, discord_info) = match discord {
        Some((uid, dname, avatar)) => (shorten_name(&dname).unwrap_or_else(|_| "Discord-Nutzer".into()), Some((uid, avatar))),
        None => match validate_name(name.as_deref().unwrap_or("")) {
            Ok(n) => (n, None),
            Err(e) => return send_and_close(socket, ServerMsg::Error { message: e.to_string() }).await,
        },
    };
    let info = JoinInfo { name, client_id, tab_id, discord: discord_info, ip, guest_key: guest, admin };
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

    // The room holds the only sender: when it lets go of this member, the connection ends.
    let pong = out_tx.downgrade();
    drop(out_tx);
    let reply = |msg: ServerMsg| {
        if let Some(tx) = pong.upgrade() {
            let _ = tx.try_send(msg);
        }
    };
    let idle = st.ws_idle;
    let (mut sink, mut stream) = socket.split();
    let mut writer = tokio::spawn(async move {
        // browsers answer pings by themselves, also in a background tab
        let mut ping = tokio::time::interval(idle / 3);
        loop {
            let msg = tokio::select! {
                msg = out_rx.recv() => msg,
                _ = ping.tick() => {
                    match tokio::time::timeout(idle, sink.send(Message::Ping(Default::default()))).await {
                        Ok(Ok(())) => continue,
                        _ => break,
                    }
                }
            };
            let Some(msg) = msg else {
                let _ = tokio::time::timeout(idle, sink.send(Message::Close(None))).await;
                break;
            };
            let last = matches!(msg, ServerMsg::Kicked { .. } | ServerMsg::Deleted);
            let Ok(json) = serde_json::to_string(&msg) else { continue };
            match tokio::time::timeout(idle, sink.send(Message::Text(json.into()))).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    tracing::debug!("WebSocket: Senden fehlgeschlagen: {e}");
                    break;
                }
                Err(_) => {
                    tracing::debug!("WebSocket: Der Browser nimmt nichts mehr an");
                    break;
                }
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
            msg = tokio::time::timeout(idle, stream.next()) => match msg.unwrap_or(None) {
                Some(Ok(Message::Text(t))) => match serde_json::from_str::<ClientMsg>(t.as_str()) {
                    Ok(ClientMsg::Ping { c }) => {
                        reply(ServerMsg::Pong { c, s: now_secs() });
                    }
                    Ok(m) => handle.send(member, m).await,
                    Err(_) => {
                        reply(ServerMsg::Error { message: "Ungültige Nachricht".into() });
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
