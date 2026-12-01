//! The user agent implementation behind [`SipService`] and [`Call`] (rsipstack based).

use crate::rtp::AudioStream;
use crate::sdp::{self, Media, OriginState, SessionDescription};
use crate::util::{
    looks_like_number, numbers_match, resolve, sanitize_user, short_hash, split_host_port,
    split_name_addr, uri_user,
};
use crate::*;
use rsipstack::dialog::authenticate::{Credential, handle_client_authenticate};
use rsipstack::dialog::dialog::{
    Dialog, DialogState, DialogStateReceiver, TerminatedReason, TransactionHandle,
};
use rsipstack::dialog::dialog_layer::DialogLayer;
use rsipstack::dialog::invitation::InviteOption;
use rsipstack::dialog::invite_dialog::InviteDialog;
use rsipstack::dialog::reinvite::ReinviteOptions;
use rsipstack::sip::prelude::*;
use rsipstack::sip::{
    Header, Method, Request, Response, SipMessage, StatusCode, StatusCodeKind, Uri,
};
use rsipstack::transaction::endpoint::Endpoint;
use rsipstack::transaction::key::{TransactionKey, TransactionRole};
use rsipstack::transaction::make_tag;
use rsipstack::transaction::transaction::Transaction;
use rsipstack::transport::udp::UdpConnection;
use rsipstack::transport::{SipAddr, TcpListenerConnection, TransportLayer};
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

const ALLOW: &str = "INVITE, ACK, CANCEL, BYE, OPTIONS, UPDATE, INFO, NOTIFY";
const BACKOFF_MIN: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(300);

fn net<E: std::fmt::Display>(e: E) -> CallError {
    CallError::Network(e.to_string())
}

// ---------------------------------------------------------------------------------------
// RTP/UDPTL port allocation

pub(crate) struct PortAllocator {
    min: u16,
    max: u16,
    next: AtomicU32,
}

impl PortAllocator {
    fn new(min: u16, max: u16) -> Self {
        let min = min.max(1024).div_ceil(2) * 2;
        let max = max.max(min + 1);
        Self {
            min,
            max,
            next: AtomicU32::new(rand::random::<u32>() % 64),
        }
    }

    async fn bind(&self, ip: IpAddr) -> std::io::Result<UdpSocket> {
        let slots = ((self.max - self.min) / 2 + 1) as u32;
        for _ in 0..slots {
            let slot = self.next.fetch_add(1, Ordering::Relaxed) % slots;
            let port = self.min + 2 * slot as u16;
            if port > self.max {
                continue;
            }
            if let Ok(s) = UdpSocket::bind(SocketAddr::new(ip, port)).await {
                return Ok(s);
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AddrInUse,
            "no free RTP port in range",
        ))
    }
}

// ---------------------------------------------------------------------------------------
// accounts

pub(crate) struct AccountRt {
    pub cfg: AccountConfig,
    /// Unique user part of our Contact for this account.
    pub contact_user: String,
    /// Resolved registrar / outbound proxy.
    target: Mutex<Option<SocketAddr>>,
    /// Address the registrar saw us at (Via received/rport).
    learned: Mutex<Option<SocketAddr>>,
    registered: AtomicBool,
}

impl AccountRt {
    fn domain(&self) -> String {
        match &self.cfg.domain {
            Some(d) if !d.is_empty() => d.clone(),
            _ => split_host_port(&self.cfg.registrar, 5060).0,
        }
    }
    fn transport(&self) -> rsipstack::sip::Transport {
        match self.cfg.transport {
            Transport::Udp => rsipstack::sip::Transport::Udp,
            Transport::Tcp => rsipstack::sip::Transport::Tcp,
        }
    }
    fn transport_param(&self) -> &'static str {
        match self.cfg.transport {
            Transport::Udp => ";transport=udp",
            Transport::Tcp => ";transport=tcp",
        }
    }
    fn credential(&self) -> Credential {
        Credential {
            username: self.cfg.username.clone(),
            password: self.cfg.password.clone(),
            realm: None,
            auth_username: self.cfg.auth_username.clone().filter(|s| !s.is_empty()),
        }
    }
    fn codecs(&self) -> Vec<Codec> {
        let mut c: Vec<Codec> = [Codec::Pcma, Codec::Pcmu]
            .into_iter()
            .filter(|c| self.cfg.codecs.contains(c))
            .collect();
        if c.is_empty() {
            c = vec![Codec::Pcma, Codec::Pcmu];
        }
        c
    }
    fn matches_number(&self, n: &str) -> bool {
        self.cfg.numbers.iter().any(|x| numbers_match(&x.number, n))
    }
}

struct AccountSlot {
    rt: Arc<AccountRt>,
    stop: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

fn contact_users(list: &[AccountConfig]) -> Vec<String> {
    list.iter()
        .map(|a| {
            let dup = list
                .iter()
                .filter(|b| b.enabled && b.username == a.username)
                .count()
                > 1;
            let base = sanitize_user(if a.username.is_empty() {
                "mecofax"
            } else {
                &a.username
            });
            if dup {
                format!("{base}-{}", short_hash(&a.id))
            } else {
                base
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// service

pub(crate) struct Inner {
    cfg: SipConfig,
    endpoint: Arc<Endpoint>,
    pub(crate) dialogs: Arc<DialogLayer>,
    sip_socket: Arc<UdpSocket>,
    sip_port: u16,
    stun_server: Option<SocketAddr>,
    stun_sip: Option<SocketAddr>,
    cancel: CancellationToken,
    accounts: Mutex<Vec<AccountSlot>>,
    status_tx: watch::Sender<Vec<AccountStatus>>,
    incoming_tx: mpsc::Sender<IncomingCall>,
    ports: PortAllocator,
    shut_down: AtomicBool,
}

impl SipService {
    /// Start the user agent. Incoming calls arrive on the returned channel.
    pub async fn start(
        cfg: SipConfig,
        accounts: Vec<AccountConfig>,
    ) -> Result<(SipService, tokio::sync::mpsc::Receiver<IncomingCall>), CallError> {
        let cancel = CancellationToken::new();
        let socket = UdpSocket::bind(cfg.bind).await.map_err(net)?;
        let local = socket.local_addr().map_err(net)?;
        let stun_server = match &cfg.nat.stun_server {
            Some(s) if !s.is_empty() => crate::stun::resolve_server(s).await,
            _ => None,
        };
        let stun_sip = match stun_server {
            Some(srv) => {
                let a = crate::stun::query(&socket, srv).await;
                info!(server = %srv, mapped = ?a, "STUN binding for SIP socket");
                a
            }
            None => None,
        };
        let external = cfg
            .nat
            .public_ip
            .map(|ip| SocketAddr::new(ip, local.port()))
            .or(stun_sip);
        let socket = Arc::new(socket);
        let udp = UdpConnection::from_socket(socket.clone(), external, Some(cancel.child_token()))
            .await
            .map_err(net)?;
        let tl = TransportLayer::new(cancel.child_token());
        tl.add_transport(udp.into());
        if accounts
            .iter()
            .any(|a| a.enabled && a.transport == Transport::Tcp)
        {
            match TcpListenerConnection::new(local, external).await {
                Ok(l) => tl.add_transport(l.into()),
                Err(e) => warn!(error = %e, "cannot start SIP TCP listener"),
            }
        }
        let endpoint = rsipstack::EndpointBuilder::new()
            .with_user_agent(&cfg.user_agent)
            .with_transport_layer(tl)
            .with_cancel_token(cancel.child_token())
            .with_option(rsipstack::transaction::endpoint::EndpointOption {
                callid_suffix: Some("mecofax".into()),
                ..Default::default()
            })
            .with_allows(vec![
                Method::Invite,
                Method::Ack,
                Method::Cancel,
                Method::Bye,
                Method::Options,
                Method::Update,
                Method::Info,
                Method::Notify,
            ])
            .build();
        let incoming = endpoint.incoming_transactions().map_err(net)?;
        let endpoint = Arc::new(endpoint);
        {
            let ep = endpoint.clone();
            tokio::spawn(async move { ep.serve().await });
        }
        let dialogs = Arc::new(DialogLayer::new(endpoint.inner.clone()));
        let (status_tx, _) = watch::channel(Vec::new());
        let (incoming_tx, incoming_rx) = mpsc::channel(16);
        info!(bind = %local, ?external, "SIP user agent started");
        let inner = Arc::new(Inner {
            ports: PortAllocator::new(cfg.rtp_port_min, cfg.rtp_port_max),
            cfg,
            endpoint,
            dialogs,
            sip_socket: socket,
            sip_port: local.port(),
            stun_server,
            stun_sip,
            cancel,
            accounts: Mutex::new(Vec::new()),
            status_tx,
            incoming_tx,
            shut_down: AtomicBool::new(false),
        });
        {
            let inner = inner.clone();
            tokio::spawn(async move { inner.incoming_loop(incoming).await });
        }
        inner.set_accounts(accounts).await;
        Ok((SipService { inner }, incoming_rx))
    }

    /// Replace the account list (re-registers changed accounts, unregisters removed).
    pub async fn set_accounts(&self, accounts: Vec<AccountConfig>) {
        self.inner.set_accounts(accounts).await
    }

    /// Current status of all accounts; the receiver updates on every change.
    pub fn status(&self) -> tokio::sync::watch::Receiver<Vec<AccountStatus>> {
        self.inner.status_tx.subscribe()
    }

    /// Place a call; resolves when answered.
    pub async fn dial(&self, req: DialRequest) -> Result<Call, CallError> {
        self.inner.dial(req).await
    }

    /// Unregister everything and stop.
    pub async fn shutdown(&self) {
        self.inner.shutdown().await
    }

    /// The local SIP port (useful with an ephemeral bind port).
    pub fn local_port(&self) -> u16 {
        self.inner.sip_port
    }
}

impl Inner {
    fn set_status(&self, id: &str, reg: RegistrationState, contact: Option<String>) {
        self.status_tx.send_modify(|v| {
            if let Some(s) = v.iter_mut().find(|s| s.account_id == id) {
                s.registration = reg;
                if contact.is_some() {
                    s.contact = contact;
                }
            }
        });
    }

    fn account(&self, id: &str) -> Option<Arc<AccountRt>> {
        self.accounts
            .lock()
            .expect("accounts")
            .iter()
            .find(|s| s.rt.cfg.id == id)
            .map(|s| s.rt.clone())
    }

    fn all_accounts(&self) -> Vec<Arc<AccountRt>> {
        self.accounts
            .lock()
            .expect("accounts")
            .iter()
            .map(|s| s.rt.clone())
            .collect()
    }

    async fn set_accounts(self: &Arc<Self>, list: Vec<AccountConfig>) {
        let users = contact_users(&list);
        let mut stop = Vec::new();
        {
            let mut slots = self.accounts.lock().expect("accounts");
            let mut i = 0;
            while i < slots.len() {
                let keep = list
                    .iter()
                    .zip(&users)
                    .any(|(c, u)| *c == slots[i].rt.cfg && *u == slots[i].rt.contact_user);
                if keep {
                    i += 1;
                } else {
                    stop.push(slots.remove(i));
                }
            }
        }
        for s in stop {
            debug!(account = %s.rt.cfg.id, "stopping account");
            s.stop.cancel();
            if let Some(t) = s.task {
                let _ = tokio::time::timeout(Duration::from_secs(8), t).await;
            }
        }
        let mut statuses = Vec::new();
        let old = self.status_tx.borrow().clone();
        {
            let mut slots = self.accounts.lock().expect("accounts");
            let mut new_slots = Vec::new();
            for (cfg, user) in list.into_iter().zip(users) {
                if let Some(pos) = slots.iter().position(|s| s.rt.cfg == cfg) {
                    let s = slots.remove(pos);
                    statuses.push(
                        old.iter()
                            .find(|x| x.account_id == cfg.id)
                            .cloned()
                            .unwrap_or(AccountStatus {
                                account_id: cfg.id.clone(),
                                registration: RegistrationState::Disabled,
                                contact: None,
                            }),
                    );
                    new_slots.push(s);
                    continue;
                }
                let active = cfg.enabled && cfg.register;
                statuses.push(AccountStatus {
                    account_id: cfg.id.clone(),
                    registration: if active {
                        RegistrationState::Registering
                    } else {
                        RegistrationState::Disabled
                    },
                    contact: None,
                });
                let rt = Arc::new(AccountRt {
                    cfg,
                    contact_user: user,
                    target: Mutex::new(None),
                    learned: Mutex::new(None),
                    registered: AtomicBool::new(false),
                });
                let stop = self.cancel.child_token();
                let task = active.then(|| {
                    let inner = self.clone();
                    let rt = rt.clone();
                    let stop = stop.clone();
                    tokio::spawn(async move { inner.registration_loop(rt, stop).await })
                });
                new_slots.push(AccountSlot { rt, stop, task });
            }
            *slots = new_slots;
        }
        self.status_tx.send_replace(statuses);
    }

    async fn shutdown(self: &Arc<Self>) {
        if self.shut_down.swap(true, Ordering::SeqCst) {
            return;
        }
        info!("SIP user agent shutting down");
        // hang up calls
        for id in self.dialogs.dialog_ids() {
            if let Some(Dialog::Invite(d)) = self.dialogs.get_dialog(&id) {
                let _ = tokio::time::timeout(Duration::from_secs(3), d.hangup()).await;
                self.dialogs.remove_dialog(&id);
            }
        }
        let slots: Vec<AccountSlot> = std::mem::take(&mut *self.accounts.lock().expect("accounts"));
        for s in &slots {
            s.stop.cancel();
        }
        for s in slots {
            if let Some(t) = s.task {
                let _ = tokio::time::timeout(Duration::from_secs(8), t).await;
            }
        }
        self.cancel.cancel();
    }

    // ---------------------------------------------------------------------------------
    // addresses

    fn local_ip_towards(&self, peer: Option<SocketAddr>) -> IpAddr {
        let bind = self.cfg.bind.ip();
        if !bind.is_unspecified() {
            return bind;
        }
        if let Some(peer) = peer {
            let any: SocketAddr = if peer.is_ipv4() {
                "0.0.0.0:0".parse().expect("addr")
            } else {
                "[::]:0".parse().expect("addr")
            };
            if let Ok(s) = std::net::UdpSocket::bind(any)
                && s.connect(peer).is_ok()
                && let Ok(a) = s.local_addr()
            {
                return a.ip();
            }
        }
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    }

    /// The address we put into Contact/Via for an account.
    fn sip_contact_addr(&self, rt: &AccountRt, peer: Option<SocketAddr>) -> SocketAddr {
        if self.cfg.nat.use_rport
            && let Some(l) = *rt.learned.lock().expect("learned")
        {
            return l;
        }
        if let Some(ip) = self.cfg.nat.public_ip {
            return SocketAddr::new(ip, self.sip_port);
        }
        if let Some(a) = self.stun_sip {
            return a;
        }
        SocketAddr::new(self.local_ip_towards(peer), self.sip_port)
    }

    fn contact_uri(&self, rt: &AccountRt, peer: Option<SocketAddr>) -> Uri {
        let a = self.sip_contact_addr(rt, peer);
        let host = match a.ip() {
            IpAddr::V6(v6) => format!("[{v6}]"),
            ip => ip.to_string(),
        };
        let s = format!(
            "sip:{}@{}:{}{}",
            rt.contact_user,
            host,
            a.port(),
            rt.transport_param()
        );
        Uri::try_from(s.as_str()).expect("valid contact uri")
    }

    async fn resolve_target(&self, rt: &AccountRt) -> Option<SocketAddr> {
        let spec = rt
            .cfg
            .outbound_proxy
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rt.cfg.registrar.clone());
        match resolve(&spec, 5060).await {
            Some(a) => {
                *rt.target.lock().expect("target") = Some(a);
                Some(a)
            }
            None => *rt.target.lock().expect("target"),
        }
    }

    fn sip_addr(&self, rt: &AccountRt, a: SocketAddr) -> SipAddr {
        SipAddr {
            r#type: Some(rt.transport()),
            addr: a.into(),
        }
    }

    /// Allocate an RTP/UDPTL socket and the address to advertise for it.
    async fn alloc_media(
        &self,
        rt: &AccountRt,
        peer: Option<SocketAddr>,
    ) -> Result<(Arc<UdpSocket>, IpAddr, u16), CallError> {
        let sock = self.ports.bind(self.cfg.bind.ip()).await.map_err(net)?;
        let port = sock.local_addr().map_err(net)?.port();
        let adv = if let Some(ip) = self.cfg.nat.public_ip {
            (ip, port)
        } else if let Some(srv) = self.stun_server {
            match crate::stun::query(&sock, srv).await {
                Some(a) => (a.ip(), a.port()),
                None => (
                    self.stun_sip
                        .map(|a| a.ip())
                        .unwrap_or_else(|| self.local_ip_towards(peer)),
                    port,
                ),
            }
        } else if let (true, Some(l)) =
            (self.cfg.nat.use_rport, *rt.learned.lock().expect("learned"))
        {
            (l.ip(), port)
        } else {
            (self.local_ip_towards(peer), port)
        };
        Ok((Arc::new(sock), adv.0, adv.1))
    }

    // ---------------------------------------------------------------------------------
    // registration

    async fn registration_loop(self: Arc<Self>, rt: Arc<AccountRt>, stop: CancellationToken) {
        let id = rt.cfg.id.clone();
        let call_id = format!("{}@mecofax", rsipstack::transaction::random_text(16));
        let mut cseq = 0u32;
        let mut expires = rt.cfg.register_expires.max(30);
        let mut backoff = BACKOFF_MIN;
        let mut rereg_for_nat = false;
        loop {
            if stop.is_cancelled() {
                break;
            }
            let r = tokio::select! {
                r = self.register_once(&rt, expires, &call_id, &mut cseq) => r,
                _ = stop.cancelled() => break,
            };
            match r {
                Ok((granted, contact)) => {
                    backoff = BACKOFF_MIN;
                    rt.registered.store(true, Ordering::SeqCst);
                    self.set_status(
                        &id,
                        RegistrationState::Registered {
                            expires_in_secs: granted,
                        },
                        Some(contact.clone()),
                    );
                    // NAT: re-register at once if the registrar saw us at another address.
                    let learned = *rt.learned.lock().expect("learned");
                    if self.cfg.nat.use_rport
                        && !rereg_for_nat
                        && let Some(l) = learned
                        && !contact.contains(&format!("@{}:{}", l.ip(), l.port()))
                    {
                        info!(account = %id, public = %l, "registrar sees a different address; updating contact");
                        rereg_for_nat = true;
                        continue;
                    }
                    rereg_for_nat = false;
                    let refresh = Duration::from_secs(((granted as u64) * 4 / 5).max(5));
                    if !self.wait_with_keepalive(&rt, refresh, &stop).await {
                        break;
                    }
                }
                Err(RegError::TooBrief(min)) => {
                    info!(account = %id, min, "423 Interval Too Brief");
                    expires = min.max(expires + 1);
                }
                Err(RegError::Failed(reason, code)) => {
                    rt.registered.store(false, Ordering::SeqCst);
                    warn!(account = %id, %reason, ?code, retry_in = ?backoff, "registration failed");
                    self.set_status(
                        &id,
                        RegistrationState::Failed {
                            reason,
                            status_code: code,
                        },
                        None,
                    );
                    if !self.wait_with_keepalive(&rt, backoff, &stop).await {
                        break;
                    }
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                }
            }
        }
        if rt.registered.swap(false, Ordering::SeqCst) {
            debug!(account = %id, "unregistering");
            let _ = tokio::time::timeout(
                Duration::from_secs(5),
                self.register_once(&rt, 0, &call_id, &mut cseq),
            )
            .await;
        }
        self.set_status(&id, RegistrationState::Disabled, None);
    }

    /// Sleep, sending NAT keep-alives. Returns false if stopped.
    async fn wait_with_keepalive(
        &self,
        rt: &AccountRt,
        dur: Duration,
        stop: &CancellationToken,
    ) -> bool {
        let deadline = tokio::time::Instant::now() + dur;
        let ka = self.cfg.nat.keepalive_secs;
        loop {
            let next = if ka > 0 {
                (tokio::time::Instant::now() + Duration::from_secs(ka as u64)).min(deadline)
            } else {
                deadline
            };
            tokio::select! {
                _ = tokio::time::sleep_until(next) => {}
                _ = stop.cancelled() => return false,
            }
            if tokio::time::Instant::now() >= deadline {
                return true;
            }
            let target = *rt.target.lock().expect("target");
            if let Some(t) = target
                && rt.cfg.transport == Transport::Udp
            {
                let _ = self.sip_socket.send_to(b"\r\n\r\n", t).await;
            }
        }
    }

    /// One REGISTER transaction (with digest auth). Returns (granted expiry, contact).
    async fn register_once(
        &self,
        rt: &AccountRt,
        expires: u32,
        call_id: &str,
        cseq: &mut u32,
    ) -> Result<(u32, String), RegError> {
        let target = self.resolve_target(rt).await.ok_or_else(|| {
            RegError::Failed(format!("cannot resolve {}", rt.cfg.registrar), None)
        })?;
        let contact_uri = self.contact_uri(rt, Some(target));
        let contact = format!("<{contact_uri}>");
        let domain = rt.domain();
        let (rhost, rport) = split_host_port(&rt.cfg.registrar, 5060);
        let req_uri = if rt.cfg.domain.as_deref().is_some_and(|d| !d.is_empty()) || rport == 5060 {
            format!("sip:{domain}")
        } else {
            format!("sip:{rhost}:{rport}")
        };
        let aor = format!("sip:{}@{}", rt.cfg.username, domain);
        let bad = |e: rsipstack::Error| RegError::Failed(e.to_string(), None);
        let req_uri =
            Uri::try_from(req_uri.as_str()).map_err(|e| RegError::Failed(e.to_string(), None))?;
        let aor_uri =
            Uri::try_from(aor.as_str()).map_err(|e| RegError::Failed(e.to_string(), None))?;
        let ep = &self.endpoint.inner;
        let via = ep
            .get_via(
                Some(self.sip_addr(rt, self.sip_contact_addr(rt, Some(target)))),
                None,
            )
            .map_err(bad)?;
        let from = rsipstack::sip::typed::From {
            display_name: None,
            uri: aor_uri.clone(),
            params: vec![],
        }
        .with_tag(make_tag());
        let to = rsipstack::sip::typed::To {
            display_name: None,
            uri: aor_uri,
            params: vec![],
        };
        *cseq += 1;
        let mut req = ep.make_request(
            Method::Register,
            req_uri,
            via,
            from,
            to,
            *cseq,
            Some(call_id.to_string().into()),
        );
        req.headers.push(Header::Contact(contact.clone().into()));
        req.headers
            .push(Header::Expires(expires.to_string().into()));
        req.headers.push(Header::Allow(ALLOW.into()));
        debug!(account = %rt.cfg.id, %target, expires, "REGISTER");
        let key = TransactionKey::from_request(&req, TransactionRole::Client).map_err(bad)?;
        let mut tx = Transaction::new_client(key, req, ep.clone(), None);
        tx.destination = Some(self.sip_addr(rt, target));
        tx.send().await.map_err(bad)?;
        let cred = rt.credential();
        let mut auth_tries = 0;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(40), tx.receive())
                .await
                .ok()
                .flatten();
            let Some(SipMessage::Response(resp)) = msg else {
                return Err(RegError::Failed("no response from registrar".into(), None));
            };
            let code = resp.status_code.code();
            debug!(account = %rt.cfg.id, code, "REGISTER response");
            match code {
                100..=199 => continue,
                401 | 407 => {
                    if auth_tries >= 2 || cred.password.is_empty() && auth_tries > 0 {
                        return Err(RegError::Failed("authentication failed".into(), Some(code)));
                    }
                    auth_tries += 1;
                    *cseq += 1;
                    tx = handle_client_authenticate(*cseq, &tx, resp, &cred)
                        .await
                        .map_err(bad)?;
                    tx.send().await.map_err(bad)?;
                }
                423 => {
                    let min = resp
                        .min_expires_header()
                        .and_then(|h| h.value().trim().parse().ok())
                        .unwrap_or(expires.max(60) * 2);
                    return Err(RegError::TooBrief(min));
                }
                200..=299 => {
                    if expires == 0 {
                        return Ok((0, contact));
                    }
                    if let Some(l) = resp
                        .via_received()
                        .and_then(|h| SocketAddr::try_from(h).ok())
                    {
                        let mut learned = rt.learned.lock().expect("learned");
                        if *learned != Some(l) {
                            debug!(account = %rt.cfg.id, public = %l, "learned public address (rport)");
                            *learned = Some(l);
                        }
                    }
                    let granted = granted_expires(&resp, &contact_uri, expires);
                    return Ok((granted, contact_uri.to_string()));
                }
                _ => {
                    let reason = resp
                        .wire_reason
                        .clone()
                        .unwrap_or_else(|| resp.status_code.text().to_string());
                    return Err(RegError::Failed(reason, Some(code)));
                }
            }
        }
    }

    // ---------------------------------------------------------------------------------
    // incoming requests

    async fn incoming_loop(self: Arc<Self>, mut rx: rsipstack::transaction::TransactionReceiver) {
        while let Some(tx) = rx.recv().await {
            let inner = self.clone();
            tokio::spawn(async move { inner.handle_transaction(tx).await });
        }
    }

    async fn handle_transaction(self: Arc<Self>, mut tx: Transaction) {
        let method = tx.original.method.clone();
        let in_dialog = tx
            .original
            .to_header()
            .ok()
            .and_then(|t| t.tag().ok().flatten())
            .is_some();
        debug!(%method, in_dialog, uri = %tx.original.uri, "incoming request");
        if in_dialog {
            match self.dialogs.match_dialog(&tx) {
                Some(Dialog::Invite(mut d)) => {
                    if let Err(e) = d.handle(&mut tx).await {
                        debug!(error = %e, "in-dialog request handling failed");
                    }
                }
                _ => {
                    if method != Method::Ack {
                        let _ = tx.reply(StatusCode::CallTransactionDoesNotExist).await;
                    }
                }
            }
            return;
        }
        match method {
            Method::Invite => self.handle_invite(tx).await,
            Method::Options => {
                let h = vec![
                    Header::Allow(ALLOW.into()),
                    Header::Other("Accept".into(), "application/sdp".into()),
                ];
                let _ = tx.reply_with(StatusCode::OK, h, None).await;
            }
            Method::Ack => {}
            Method::Notify => {
                let _ = tx.reply(StatusCode::OK).await;
            }
            Method::Bye | Method::Cancel | Method::Update | Method::Info | Method::PRack => {
                let _ = tx.reply(StatusCode::CallTransactionDoesNotExist).await;
            }
            _ => {
                let _ = tx.reply(StatusCode::MethodNotAllowed).await;
            }
        }
    }

    fn find_account(&self, req: &Request, src: Option<SocketAddr>) -> Option<Arc<AccountRt>> {
        let accounts: Vec<Arc<AccountRt>> = self
            .all_accounts()
            .into_iter()
            .filter(|a| a.cfg.enabled)
            .collect();
        let ruri_user = req
            .uri
            .auth
            .as_ref()
            .map(|a| a.user.clone())
            .unwrap_or_default();
        let to_user = req
            .to_header()
            .ok()
            .and_then(|t| uri_user(&split_name_addr(t.value()).1))
            .unwrap_or_default();
        let from_src = |a: &Arc<AccountRt>| {
            src.is_some_and(|s| {
                a.target
                    .lock()
                    .expect("target")
                    .is_some_and(|t| t.ip() == s.ip())
            })
        };
        let pick = |c: Vec<&Arc<AccountRt>>| -> Option<Arc<AccountRt>> {
            match c.len() {
                0 => None,
                1 => Some(c[0].clone()),
                _ => c
                    .iter()
                    .find(|a| from_src(a))
                    .copied()
                    .or(c.first().copied())
                    .cloned(),
            }
        };
        // 1. our unique contact user in the Request-URI
        if let Some(a) = accounts
            .iter()
            .find(|a| !ruri_user.is_empty() && a.contact_user == ruri_user)
        {
            return Some(a.clone());
        }
        // 2. Request-URI / To user = account username or one of its numbers
        for user in [&ruri_user, &to_user] {
            if user.is_empty() {
                continue;
            }
            let c: Vec<_> = accounts
                .iter()
                .filter(|a| a.cfg.username == *user || a.matches_number(user))
                .collect();
            if let Some(a) = pick(c) {
                return Some(a);
            }
        }
        // 3. the registrar the request came from
        if let Some(a) = pick(accounts.iter().filter(|a| from_src(a)).collect()) {
            return Some(a);
        }
        // 4. a single account
        (accounts.len() == 1).then(|| accounts[0].clone())
    }

    async fn handle_invite(self: Arc<Self>, mut tx: Transaction) {
        // Immediate 100 Trying (stops retransmissions; rsipstack skips its own when we
        // send 180 before its INVITE handler runs).
        if let Err(e) = tx.send_trying().await {
            debug!(error = %e, "cannot send 100 Trying");
        }
        let req = tx.original.clone();
        let src = tx
            .connection
            .as_ref()
            .and_then(|c| c.get_remote_addr())
            .and_then(|a| a.get_socketaddr().ok());
        let call_id = req
            .call_id_header()
            .map(|c| c.value().to_string())
            .unwrap_or_default();
        let Some(rt) = self.find_account(&req, src) else {
            info!(%call_id, uri = %req.uri, "incoming INVITE for unknown account → 404");
            let _ = tx.reply(StatusCode::NotFound).await;
            return;
        };
        // called / calling numbers
        let ruri_user = req
            .uri
            .auth
            .as_ref()
            .map(|a| a.user.clone())
            .unwrap_or_default();
        let to_user = req
            .to_header()
            .ok()
            .and_then(|t| uri_user(&split_name_addr(t.value()).1))
            .unwrap_or_default();
        let called = if looks_like_number(&ruri_user)
            && ruri_user != rt.cfg.username
            && ruri_user != rt.contact_user
        {
            ruri_user.clone()
        } else {
            to_user.clone()
        };
        // A call addressed to the line itself (username/contact, no number information,
        // e.g. a PBX ringing the extension) is always accepted for this account.
        let addressed_to_line = called.is_empty()
            || called == rt.cfg.username
            || called == rt.contact_user;
        if !rt.cfg.numbers.is_empty() && !addressed_to_line {
            let ok = [&called, &to_user, &ruri_user]
                .iter()
                .any(|n| !n.is_empty() && rt.matches_number(n));
            if !ok {
                info!(%call_id, account = %rt.cfg.id, %called, "called number not configured → 404");
                let _ = tx.reply(StatusCode::NotFound).await;
                return;
            }
        }
        let remote = caller_party(&req);
        // offer
        let offer = if req.body.is_empty() {
            None
        } else {
            match SessionDescription::parse(&String::from_utf8_lossy(&req.body)) {
                Ok(s) => Some(s),
                Err(e) => {
                    info!(%call_id, error = %e, "bad SDP → 400");
                    let _ = tx.reply(StatusCode::BadRequest).await;
                    return;
                }
            }
        };
        if let Some(o) = &offer {
            let t38_ok = rt.cfg.t38 != T38Mode::Off && o.t38().is_some();
            let audio_ok = o
                .audio()
                .is_some_and(|m| sdp::choose_codec(m, &rt.codecs()).is_some());
            if !t38_ok && !audio_ok {
                info!(%call_id, "no acceptable media in offer → 488");
                let _ = tx.reply(StatusCode::NotAcceptableHere).await;
                return;
            }
        }
        info!(%call_id, account = %rt.cfg.id, %called, caller = %remote.number, "incoming call");
        let (state_tx, state_rx) = self.dialogs.new_dialog_state_channel();
        let contact = self.contact_uri(&rt, src);
        let dialog =
            match self
                .dialogs
                .get_or_create_server_invite(&tx, state_tx, None, Some(contact))
            {
                Ok(d) => d,
                Err(e) => {
                    warn!(error = %e, "cannot create dialog");
                    let _ = tx.reply(StatusCode::ServerInternalError).await;
                    return;
                }
            };
        {
            let mut d = dialog.clone();
            tokio::spawn(async move {
                if let Err(e) = d.handle(&mut tx).await {
                    debug!(error = %e, "INVITE transaction ended with error");
                }
            });
        }
        let _ = dialog.ringing(None, None);
        let core = CallCore::new(
            self.clone(),
            rt.clone(),
            dialog.clone(),
            true,
            remote,
            called,
            src,
        )
        .with_offer(offer);
        core.spawn_actor(state_rx);
        let call = Call { c: core };
        if let Err(e) = self.incoming_tx.try_send(IncomingCall { call }) {
            warn!(%call_id, "incoming call queue full/closed → 486");
            let IncomingCall { mut call } = match e {
                mpsc::error::TrySendError::Full(c) | mpsc::error::TrySendError::Closed(c) => c,
            };
            call.c.finished = true;
            let _ = dialog.reject(Some(StatusCode::BusyHere), None);
        }
    }

    // ---------------------------------------------------------------------------------
    // outgoing

    async fn dial(self: &Arc<Self>, req: DialRequest) -> Result<Call, CallError> {
        let rt = self
            .account(&req.account_id)
            .ok_or(CallError::UnknownAccount)?;
        if !rt.cfg.enabled {
            return Err(CallError::UnknownAccount);
        }
        if rt.cfg.register && !rt.registered.load(Ordering::SeqCst) {
            return Err(CallError::NotRegistered);
        }
        let target = self
            .resolve_target(&rt)
            .await
            .ok_or_else(|| CallError::Network("cannot resolve registrar".into()))?;
        let domain = rt.domain();
        let num = req.from_number.as_deref().and_then(|n| {
            rt.cfg
                .numbers
                .iter()
                .find(|x| x.number == n)
                .or_else(|| rt.cfg.numbers.iter().find(|x| numbers_match(&x.number, n)))
        });
        let caller_id = num
            .and_then(|n| n.outgoing_caller_id.clone())
            .filter(|s| !s.is_empty());
        let prefix = num.and_then(|n| n.dial_prefix.clone()).unwrap_or_default();
        let dest = req.destination.trim();
        let callee = if dest.starts_with("sip:") || dest.starts_with("sips:") {
            dest.to_string()
        } else if dest.contains('@') {
            format!("sip:{dest}")
        } else {
            let clean: String = dest
                .chars()
                .filter(|c| c.is_ascii_digit() || "+*#".contains(*c))
                .collect();
            format!("sip:{prefix}{clean}@{domain}")
        };
        let callee = Uri::try_from(callee.as_str()).map_err(|e| CallError::Rejected {
            code: 484,
            reason: e.to_string(),
        })?;
        let from_user = caller_id.clone().unwrap_or_else(|| rt.cfg.username.clone());
        let caller = Uri::try_from(format!("sip:{from_user}@{domain}").as_str()).map_err(net)?;
        let (sock, ip, port) = self.alloc_media(&rt, Some(target)).await?;
        let mut origin = OriginState::new(ip);
        let codecs = rt.codecs();
        let offer = sdp::audio_sdp(&origin, ip, port, &codecs);
        let mut headers = vec![Header::Allow(ALLOW.into())];
        if let Some(cid) = &caller_id {
            headers.push(Header::PPreferredIdentity(
                format!("<sip:{cid}@{domain}>").into(),
            ));
        }
        let opt = InviteOption {
            caller_display_name: rt.cfg.display_name.clone().filter(|s| !s.is_empty()),
            caller,
            callee: callee.clone(),
            destination: Some(self.sip_addr(&rt, target)),
            content_type: Some("application/sdp".into()),
            offer: Some(sdp::render(&offer)),
            contact: self.contact_uri(&rt, Some(target)),
            credential: Some(rt.credential()),
            headers: Some(headers),
            ..Default::default()
        };
        info!(account = %rt.cfg.id, %callee, "dialing");
        let (state_tx, state_rx) = self.dialogs.new_dialog_state_channel();
        let (dialog, mut handle) = self.dialogs.do_invite_async(opt, state_tx).map_err(net)?;
        let ring = Duration::from_secs(req.timeout_secs.max(1) as u64);
        let res = match tokio::time::timeout(ring, &mut handle).await {
            Ok(r) => r,
            Err(_) => {
                info!(%callee, "ring timeout, cancelling");
                let _ = dialog.cancel().await;
                let _ = tokio::time::timeout(Duration::from_secs(10), &mut handle).await;
                self.dialogs.remove_dialog(&dialog.id());
                return Err(CallError::NoAnswer);
            }
        };
        let resp = match res {
            Ok(Ok((_, resp))) => resp,
            Ok(Err(e)) => return Err(net(e)),
            Err(e) => return Err(net(e)),
        };
        let Some(resp) = resp else {
            self.dialogs.remove_dialog(&dialog.id());
            return Err(CallError::NoAnswer);
        };
        let code = resp.status_code.code();
        if resp.status_code.kind() != StatusCodeKind::Successful {
            self.dialogs.remove_dialog(&dialog.id());
            info!(%callee, code, "call failed");
            return Err(match code {
                486 | 600 => CallError::Busy,
                408 | 480 | 487 => CallError::NoAnswer,
                _ => CallError::Rejected {
                    code,
                    reason: resp
                        .wire_reason
                        .clone()
                        .unwrap_or_else(|| resp.status_code.text().to_string()),
                },
            });
        }
        let remote = Party {
            number: req.destination.clone(),
            display_name: None,
        };
        let mut core = CallCore::new(
            self.clone(),
            rt.clone(),
            dialog.clone(),
            false,
            remote,
            req.destination.clone(),
            Some(target),
        );
        core.answered = true;
        // media from the answer
        let answer = SessionDescription::parse(&String::from_utf8_lossy(&resp.body)).ok();
        let Some(answer) = answer else {
            core.finished = true;
            let _ = dialog.bye().await;
            self.dialogs.remove_dialog(&dialog.id());
            return Err(CallError::NoMedia);
        };
        if let (Some(m), true) = (answer.t38(), rt.cfg.t38 != T38Mode::Off) {
            // The remote answered our audio offer with T.38 (non-standard but seen).
            let remote_params = sdp::parse_t38(m);
            let ch = T38Channel {
                socket: sock,
                remote: SocketAddr::new(answer.media_addr(m).unwrap_or(target.ip()), m.port),
                params: sdp::session_params(&sdp::t38_offer_params(), &remote_params),
            };
            core.t38 = Some(ch);
            core.pending.push_back(CallEvent::SwitchedToT38);
            core.shared.lock().expect("media").t38 = true;
        } else if let Some(m) = answer.audio() {
            let codec = m.codecs().into_iter().find(|c| codecs.contains(c));
            let Some(codec) = codec else {
                core.finished = true;
                let _ = dialog.bye().await;
                self.dialogs.remove_dialog(&dialog.id());
                return Err(CallError::NoMedia);
            };
            let ra = SocketAddr::new(answer.media_addr(m).unwrap_or(target.ip()), m.port);
            let remote = Arc::new(Mutex::new(ra));
            core.audio = Some(AudioStream::start(sock, remote.clone(), codec));
            let mut ms = core.shared.lock().expect("media");
            ms.audio_remote = Some(remote);
            ms.codec = Some(codec);
        } else {
            core.finished = true;
            let _ = dialog.bye().await;
            self.dialogs.remove_dialog(&dialog.id());
            return Err(CallError::NoMedia);
        }
        {
            let mut ms = core.shared.lock().expect("media");
            origin.address = ip;
            ms.origin = origin;
            ms.local_sdp = Some(offer);
            ms.media_ip = ip;
        }
        core.spawn_actor(state_rx);
        info!(call = %core.id, "call established");
        Ok(Call { c: core })
    }
}

enum RegError {
    TooBrief(u32),
    Failed(String, Option<u16>),
}

fn granted_expires(resp: &Response, ours: &Uri, requested: u32) -> u32 {
    let ours_s = ours.to_string();
    let our_host = format!("{}", ours.host_with_port);
    for h in resp.headers.iter() {
        if let Header::Contact(c) = h {
            for part in c.value().split(',') {
                let (_, uri) = split_name_addr(part);
                if (uri == ours_s
                    || (uri.contains(&our_host)
                        && uri_user(&uri) == ours.auth.as_ref().map(|a| a.user.clone())))
                    && let Some(e) = part
                        .split(';')
                        .find_map(|p| p.trim().strip_prefix("expires="))
                    && let Ok(v) = e.trim().parse()
                {
                    return v;
                }
            }
        }
    }
    resp.expires_header()
        .and_then(|h| h.value().trim().parse().ok())
        .unwrap_or(requested)
}

fn caller_party(req: &Request) -> Party {
    let pai = req.headers.iter().find_map(|h| match h {
        Header::PAssertedIdentity(p) => Some(p.value().to_string()),
        Header::Other(n, v) if n.eq_ignore_ascii_case("P-Asserted-Identity") => Some(v.clone()),
        _ => None,
    });
    let from = req.from_header().ok().map(|f| f.value().to_string());
    let parse = |v: &str| {
        let first = v.split(',').next().unwrap_or(v);
        let (disp, uri) = split_name_addr(first);
        (disp, uri_user(&uri).unwrap_or_default())
    };
    let (fd, fu) = from.as_deref().map(parse).unwrap_or_default();
    let (pd, pu) = pai.as_deref().map(parse).unwrap_or_default();
    let mut number = if !pu.is_empty() { pu } else { fu };
    if number.eq_ignore_ascii_case("anonymous") || number.eq_ignore_ascii_case("unknown") {
        number.clear();
    }
    Party {
        number,
        display_name: pd
            .or(fd)
            .filter(|d| !d.is_empty() && !d.eq_ignore_ascii_case("anonymous")),
    }
}

// ---------------------------------------------------------------------------------------
// calls

pub(crate) struct MediaState {
    origin: OriginState,
    media_ip: IpAddr,
    /// Currently in T.38 mode.
    t38: bool,
    local_sdp: Option<SessionDescription>,
    audio_remote: Option<Arc<Mutex<SocketAddr>>>,
    codec: Option<Codec>,
    /// We ended the call ourselves (for log/reason texts).
    local_end: bool,
}

pub(crate) enum Internal {
    Confirmed,
    Ended(String),
    SwitchedT38(T38Channel),
    SwitchedAudio(AudioStream),
}

pub(crate) struct CallCore {
    id: String,
    account_id: String,
    remote: Party,
    called: String,
    inner: Arc<Inner>,
    rt: Arc<AccountRt>,
    dialog: InviteDialog,
    incoming: bool,
    answered: bool,
    finished: bool,
    ended: bool,
    peer: Option<SocketAddr>,
    shared: Arc<Mutex<MediaState>>,
    tx: mpsc::UnboundedSender<Internal>,
    rx: mpsc::UnboundedReceiver<Internal>,
    pending: VecDeque<CallEvent>,
    audio: Option<AudioStream>,
    t38: Option<T38Channel>,
    offer: Option<SessionDescription>,
}

impl CallCore {
    fn new(
        inner: Arc<Inner>,
        rt: Arc<AccountRt>,
        dialog: InviteDialog,
        incoming: bool,
        remote: Party,
        called: String,
        peer: Option<SocketAddr>,
    ) -> CallCore {
        let (tx, rx) = mpsc::unbounded_channel();
        let ip = inner.local_ip_towards(peer);
        CallCore {
            id: dialog.id().call_id.clone(),
            account_id: rt.cfg.id.clone(),
            remote,
            called,
            inner,
            rt,
            dialog,
            incoming,
            answered: false,
            finished: false,
            ended: false,
            peer,
            shared: Arc::new(Mutex::new(MediaState {
                origin: OriginState::new(ip),
                media_ip: ip,
                t38: false,
                local_sdp: None,
                audio_remote: None,
                codec: None,
                local_end: false,
            })),
            tx,
            rx,
            pending: VecDeque::new(),
            audio: None,
            t38: None,
            offer: None,
        }
    }

    fn with_offer(mut self, offer: Option<SessionDescription>) -> Self {
        self.offer = offer;
        self
    }

    fn spawn_actor(&self, states: DialogStateReceiver) {
        let actor = Actor {
            inner: self.inner.clone(),
            rt: self.rt.clone(),
            shared: self.shared.clone(),
            tx: self.tx.clone(),
            peer: self.peer,
            dialog_id: self.dialog.id(),
        };
        tokio::spawn(actor.run(states));
    }

    /// Apply internal messages without blocking.
    fn sync(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            if let Some(e) = self.apply(m) {
                self.pending.push_back(e);
            }
        }
    }

    fn apply(&mut self, m: Internal) -> Option<CallEvent> {
        match m {
            Internal::Confirmed => None,
            Internal::Ended(reason) => {
                self.ended = true;
                self.finished = true;
                Some(CallEvent::Ended { reason })
            }
            Internal::SwitchedT38(ch) => {
                self.audio = None;
                self.t38 = Some(ch);
                Some(CallEvent::SwitchedToT38)
            }
            Internal::SwitchedAudio(a) => {
                self.t38 = None;
                self.audio = Some(a);
                Some(CallEvent::SwitchedToAudio)
            }
        }
    }

    async fn answer(&mut self) -> Result<(), CallError> {
        if !self.incoming || self.answered {
            return Ok(());
        }
        self.sync();
        if self.ended {
            return Err(CallError::Ended);
        }
        let rt = self.rt.clone();
        let (sock, ip, port) = self.inner.alloc_media(&rt, self.peer).await?;
        let offer = self.offer.clone();
        let mut ms_origin = OriginState::new(ip);
        let peer_ip = self.peer.map(|p| p.ip()).unwrap_or(ip);
        let mut start_audio: Option<(SocketAddr, Codec)> = None;
        let answer = match &offer {
            Some(o) if rt.cfg.t38 != T38Mode::Off && o.t38().is_some() => {
                let m = o.t38().expect("t38");
                let (ours, session) = sdp::t38_answer(&sdp::parse_t38(m));
                let remote = SocketAddr::new(o.media_addr(m).unwrap_or(peer_ip), m.port);
                self.t38 = Some(T38Channel {
                    socket: sock.clone(),
                    remote,
                    params: session,
                });
                self.pending.push_back(CallEvent::SwitchedToT38);
                self.shared.lock().expect("media").t38 = true;
                answer_with(o, &ms_origin, ip, |x| {
                    (std::ptr::eq(x, m)).then(|| sdp::t38_media(port, &ours))
                })
            }
            Some(o) => {
                let m = o.audio().ok_or(CallError::NoMedia)?;
                let codec = sdp::choose_codec(m, &rt.codecs()).ok_or(CallError::NoMedia)?;
                start_audio = Some((
                    SocketAddr::new(o.media_addr(m).unwrap_or(peer_ip), m.port),
                    codec,
                ));
                answer_with(o, &ms_origin, ip, |x| {
                    std::ptr::eq(x, m).then(|| sdp::audio_media(port, &[codec], false))
                })
            }
            None => sdp::audio_sdp(&ms_origin, ip, port, &rt.codecs()),
        };
        let body = sdp::render(&answer);
        {
            let mut ms = self.shared.lock().expect("media");
            ms_origin.address = ip;
            ms.origin = ms_origin;
            ms.media_ip = ip;
            ms.local_sdp = Some(answer);
        }
        self.dialog
            .accept(
                Some(vec![Header::ContentType("application/sdp".into())]),
                Some(body),
            )
            .map_err(net)?;
        // wait for the ACK
        let deadline = tokio::time::Instant::now() + Duration::from_secs(34);
        loop {
            let m = match tokio::time::timeout_at(deadline, self.rx.recv()).await {
                Ok(Some(m)) => m,
                Ok(None) => return Err(CallError::Ended),
                Err(_) => return Err(CallError::Network("no ACK received".into())),
            };
            match m {
                Internal::Confirmed => break,
                other => {
                    if let Some(e) = self.apply(other) {
                        let ended = matches!(e, CallEvent::Ended { .. });
                        self.pending.push_back(e);
                        if ended {
                            return Err(CallError::Ended);
                        }
                    }
                }
            }
        }
        self.answered = true;
        if offer.is_none() {
            // delayed offer: the answer is in the ACK
            let ack = self.dialog.last_remote_ack();
            let ans =
                ack.and_then(|a| SessionDescription::parse(&String::from_utf8_lossy(&a.body)).ok());
            if let Some(ans) = ans
                && let Some(m) = ans.audio()
                && let Some(c) = m.codecs().into_iter().find(|c| rt.codecs().contains(c))
            {
                start_audio = Some((
                    SocketAddr::new(ans.media_addr(m).unwrap_or(peer_ip), m.port),
                    c,
                ));
            }
            if start_audio.is_none() {
                warn!(call = %self.id, "no usable SDP answer in ACK");
                start_audio = Some((SocketAddr::new(peer_ip, 9), rt.codecs()[0]));
            }
        }
        if let Some((ra, codec)) = start_audio {
            let remote = Arc::new(Mutex::new(ra));
            self.audio = Some(AudioStream::start(sock, remote.clone(), codec));
            let mut ms = self.shared.lock().expect("media");
            ms.audio_remote = Some(remote);
            ms.codec = Some(codec);
        }
        info!(call = %self.id, t38 = self.t38.is_some(), "call answered");
        Ok(())
    }

    async fn request_t38_with_rate(&mut self, max_bit_rate: u32) -> Result<(), CallError> {
        self.sync();
        if self.ended {
            return Err(CallError::Ended);
        }
        if self.t38.is_some() {
            return Ok(());
        }
        if self.rt.cfg.t38 == T38Mode::Off {
            return Err(CallError::NoMedia);
        }
        let (sock, ip, port) = self.inner.alloc_media(&self.rt, self.peer).await?;
        let ours = sdp::t38_offer_params_for(max_bit_rate);
        let offer = {
            let mut ms = self.shared.lock().expect("media");
            ms.origin.bump();
            ms.origin.address = ip;
            sdp::t38_sdp(&ms.origin, ip, port, &ours)
        };
        let req = self
            .dialog
            .prepare_reinvite(
                Some(vec![Header::ContentType("application/sdp".into())]),
                Some(sdp::render(&offer)),
            )
            .map_err(net)?;
        info!(call = %self.id, "sending T.38 re-INVITE");
        let resp = self
            .dialog
            .send_reinvite(req, ReinviteOptions::default())
            .await
            .map_err(net)?;
        let Some(resp) = resp else {
            return Err(CallError::Network("no response to re-INVITE".into()));
        };
        let code = resp.status_code.code();
        if resp.status_code.kind() != StatusCodeKind::Successful {
            info!(call = %self.id, code, "T.38 re-INVITE rejected, staying in audio");
            return Err(CallError::Rejected {
                code,
                reason: resp
                    .wire_reason
                    .clone()
                    .unwrap_or_else(|| resp.status_code.text().to_string()),
            });
        }
        let ans = SessionDescription::parse(&String::from_utf8_lossy(&resp.body)).map_err(net)?;
        let Some(m) = ans.t38() else {
            warn!(call = %self.id, "re-INVITE accepted without T.38 media");
            return Err(CallError::NoMedia);
        };
        let remote_params = sdp::parse_t38(m);
        let peer_ip = self.peer.map(|p| p.ip()).unwrap_or(ip);
        let remote = SocketAddr::new(ans.media_addr(m).unwrap_or(peer_ip), m.port);
        self.t38 = Some(T38Channel {
            socket: sock,
            remote,
            params: sdp::session_params(&ours, &remote_params),
        });
        self.audio = None;
        {
            let mut ms = self.shared.lock().expect("media");
            ms.t38 = true;
            ms.local_sdp = Some(offer);
        }
        info!(call = %self.id, %remote, "switched to T.38");
        Ok(())
    }

    async fn next_event(&mut self) -> CallEvent {
        if let Some(e) = self.pending.pop_front() {
            return e;
        }
        if self.ended {
            return CallEvent::Ended {
                reason: "call ended".into(),
            };
        }
        loop {
            match self.rx.recv().await {
                Some(m) => {
                    if let Some(e) = self.apply(m) {
                        return e;
                    }
                }
                None => {
                    self.ended = true;
                    return CallEvent::Ended {
                        reason: "call closed".into(),
                    };
                }
            }
        }
    }

    async fn hangup(&mut self) {
        self.sync();
        if self.finished {
            return;
        }
        self.finished = true;
        self.shared.lock().expect("media").local_end = true;
        if self.incoming && !self.answered {
            let _ = self
                .dialog
                .reject(Some(StatusCode::TemporarilyUnavailable), None);
        } else {
            let _ = tokio::time::timeout(Duration::from_secs(5), self.dialog.hangup()).await;
        }
        self.inner.dialogs.remove_dialog(&self.dialog.id());
        self.audio = None;
        self.t38 = None;
    }
}

impl Drop for CallCore {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let dialog = self.dialog.clone();
        let inner = self.inner.clone();
        let unanswered = self.incoming && !self.answered;
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move {
                if unanswered {
                    let _ = dialog.reject(Some(StatusCode::TemporarilyUnavailable), None);
                } else {
                    let _ = tokio::time::timeout(Duration::from_secs(5), dialog.hangup()).await;
                }
                inner.dialogs.remove_dialog(&dialog.id());
            });
        }
    }
}

/// Build an answer with the same m-lines as the offer: `pick` returns our media for the
/// accepted section, all others are rejected (port 0).
fn answer_with(
    offer: &SessionDescription,
    origin: &OriginState,
    ip: IpAddr,
    pick: impl Fn(&Media) -> Option<Media>,
) -> SessionDescription {
    let media = offer
        .media
        .iter()
        .map(|m| pick(m).unwrap_or_else(|| sdp::rejected(m)))
        .collect();
    SessionDescription {
        origin: origin.origin(),
        session_name: "MecoFax".into(),
        connection: Some(ip),
        attributes: Vec::new(),
        media,
    }
}

impl Call {
    pub fn id(&self) -> &str {
        &self.c.id
    }
    pub fn account_id(&self) -> &str {
        &self.c.account_id
    }
    pub fn remote(&self) -> &Party {
        &self.c.remote
    }
    /// The number that was called (incoming) or dialed (outgoing).
    pub fn called_number(&self) -> &str {
        &self.c.called
    }
    /// For incoming calls: answer (200 OK). No-op for outgoing calls.
    pub async fn answer(&mut self) -> Result<(), CallError> {
        self.c.answer().await
    }
    /// For incoming calls: reject with a status code (e.g. 486 Busy Here, 603 Decline).
    pub async fn reject(mut self, code: u16) -> Result<(), CallError> {
        self.c.sync();
        if self.c.ended {
            return Err(CallError::Ended);
        }
        self.c.finished = true;
        self.c.shared.lock().expect("media").local_end = true;
        if !self.c.incoming || self.c.answered {
            let _ = self.c.dialog.hangup().await;
        } else {
            self.c
                .dialog
                .reject(Some(StatusCode::from(code)), None)
                .map_err(net)?;
        }
        self.c.inner.dialogs.remove_dialog(&self.c.dialog.id());
        Ok(())
    }
    /// The audio stream (available once the call is established and while in audio mode).
    pub fn audio(&mut self) -> Option<&mut AudioStream> {
        self.c.sync();
        self.c.audio.as_mut()
    }
    /// Current T.38 channel, after `SwitchedToT38` or a successful `request_t38`.
    pub fn t38(&self) -> Option<&T38Channel> {
        self.c.t38.as_ref()
    }
    /// Send a T.38 re-INVITE (up to 33,600 bit/s, T.38 v3). Ok(()) when accepted (then
    /// `t38()` is Some); an Err (e.g. 488) leaves the call in audio mode.
    pub async fn request_t38(&mut self) -> Result<(), CallError> {
        self.c.request_t38_with_rate(33600).await
    }
    /// Send a T.38 re-INVITE with an explicit maximum bit-rate cap (`<= 14400` offers v0,
    /// `> 14400` offers v3 for V.34 Super G3).
    pub async fn request_t38_with_rate(&mut self, max_bit_rate: u32) -> Result<(), CallError> {
        self.c.request_t38_with_rate(max_bit_rate).await
    }
    /// Wait for the next call event. Cancel-safe.
    pub async fn next_event(&mut self) -> CallEvent {
        self.c.next_event().await
    }
    pub async fn hangup(mut self) {
        self.c.hangup().await
    }
    /// True for calls we received.
    pub fn is_incoming(&self) -> bool {
        self.c.incoming
    }
}

// ---------------------------------------------------------------------------------------
// per-call actor: dialog state changes, re-INVITE/UPDATE handling

struct Actor {
    inner: Arc<Inner>,
    rt: Arc<AccountRt>,
    shared: Arc<Mutex<MediaState>>,
    tx: mpsc::UnboundedSender<Internal>,
    peer: Option<SocketAddr>,
    dialog_id: rsipstack::dialog::DialogId,
}

impl Actor {
    async fn run(self, mut states: DialogStateReceiver) {
        while let Some(st) = states.recv().await {
            match st {
                DialogState::Confirmed(..) => {
                    let _ = self.tx.send(Internal::Confirmed);
                }
                DialogState::Updated(_, req, handle) => self.on_offer(req, handle).await,
                DialogState::Options(_, _, h)
                | DialogState::Info(_, _, h)
                | DialogState::Notify(_, _, h)
                | DialogState::Message(_, _, h) => {
                    let _ = h.reply(StatusCode::OK).await;
                }
                DialogState::Refer(_, _, h) | DialogState::Publish(_, _, h) => {
                    let _ = h.reply(StatusCode::MethodNotAllowed).await;
                }
                DialogState::Terminated(_, reason) => {
                    let local = self.shared.lock().expect("media").local_end;
                    let r = match reason {
                        _ if local => "local hangup".to_string(),
                        TerminatedReason::UacCancel => "cancelled".to_string(),
                        TerminatedReason::UacBye | TerminatedReason::UasBye => {
                            "remote hangup".to_string()
                        }
                        TerminatedReason::Timeout => "timeout".to_string(),
                        other => format!("{other:?}"),
                    };
                    info!(call = %self.dialog_id.call_id, reason = %r, "call ended");
                    let _ = self.tx.send(Internal::Ended(r));
                    self.inner.dialogs.remove_dialog(&self.dialog_id);
                    break;
                }
                _ => {}
            }
        }
    }

    async fn respond_sdp(&self, h: &TransactionHandle, sdp_: &SessionDescription) {
        let _ = h
            .respond(
                StatusCode::OK,
                Some(vec![Header::ContentType("application/sdp".into())]),
                Some(sdp::render(sdp_)),
            )
            .await;
    }

    async fn on_offer(&self, req: Request, h: TransactionHandle) {
        let call = &self.dialog_id.call_id;
        let is_invite = req.method == Method::Invite;
        let current = self.shared.lock().expect("media").local_sdp.clone();
        if req.body.is_empty() {
            // session refresh / offerless re-INVITE: offer our current SDP
            match (is_invite, current) {
                (true, Some(s)) => self.respond_sdp(&h, &s).await,
                _ => {
                    let _ = h.reply(StatusCode::OK).await;
                }
            }
            return;
        }
        let Ok(offer) = SessionDescription::parse(&String::from_utf8_lossy(&req.body)) else {
            let _ = h.reply(StatusCode::BadRequest).await;
            return;
        };
        let in_t38 = self.shared.lock().expect("media").t38;
        let peer_ip = self
            .peer
            .map(|p| p.ip())
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
        if let Some(m) = offer.t38() {
            if self.rt.cfg.t38 == T38Mode::Off {
                info!(%call, "T.38 re-INVITE rejected (T.38 disabled) → 488");
                let _ = h.reply(StatusCode::NotAcceptableHere).await;
                return;
            }
            if in_t38 {
                if let Some(s) = current {
                    self.respond_sdp(&h, &s).await;
                }
                return;
            }
            let (sock, ip, port) = match self.inner.alloc_media(&self.rt, self.peer).await {
                Ok(v) => v,
                Err(e) => {
                    warn!(%call, error = %e, "no UDPTL port");
                    let _ = h.reply(StatusCode::ServiceUnavailable).await;
                    return;
                }
            };
            let (ours, session) = sdp::t38_answer(&sdp::parse_t38(m));
            let answer = {
                let mut ms = self.shared.lock().expect("media");
                ms.origin.bump();
                ms.origin.address = ip;
                let a = answer_with(&offer, &ms.origin, ip, |x| {
                    std::ptr::eq(x, m).then(|| sdp::t38_media(port, &ours))
                });
                ms.local_sdp = Some(a.clone());
                ms.t38 = true;
                a
            };
            let remote = SocketAddr::new(offer.media_addr(m).unwrap_or(peer_ip), m.port);
            info!(%call, %remote, version = session.version, "accepting T.38 re-INVITE");
            self.respond_sdp(&h, &answer).await;
            let _ = self.tx.send(Internal::SwitchedT38(T38Channel {
                socket: sock,
                remote,
                params: session,
            }));
            return;
        }
        if let Some(m) = offer.audio() {
            let Some(codec) = sdp::choose_codec(m, &self.rt.codecs()) else {
                let _ = h.reply(StatusCode::NotAcceptableHere).await;
                return;
            };
            let remote = SocketAddr::new(offer.media_addr(m).unwrap_or(peer_ip), m.port);
            if !in_t38 {
                // refresh or remote address change
                let (ar, cur) = {
                    let ms = self.shared.lock().expect("media");
                    (ms.audio_remote.clone(), ms.local_sdp.clone())
                };
                if let Some(ar) = ar {
                    let mut r = ar.lock().expect("remote");
                    if *r != remote {
                        debug!(%call, from = %*r, to = %remote, "remote RTP address changed");
                        *r = remote;
                    }
                }
                match cur {
                    Some(s) => self.respond_sdp(&h, &s).await,
                    None => {
                        let _ = h.reply(StatusCode::OK).await;
                    }
                }
                return;
            }
            info!(%call, "re-INVITE back to audio (from T.38)");
            let (sock, ip, port) = match self.inner.alloc_media(&self.rt, self.peer).await {
                Ok(v) => v,
                Err(_) => {
                    let _ = h.reply(StatusCode::ServiceUnavailable).await;
                    return;
                }
            };
            let answer = {
                let mut ms = self.shared.lock().expect("media");
                ms.origin.bump();
                ms.origin.address = ip;
                let a = answer_with(&offer, &ms.origin, ip, |x| {
                    std::ptr::eq(x, m).then(|| sdp::audio_media(port, &[codec], false))
                });
                ms.local_sdp = Some(a.clone());
                ms.t38 = false;
                a
            };
            self.respond_sdp(&h, &answer).await;
            let ra = Arc::new(Mutex::new(remote));
            let stream = AudioStream::start(sock, ra.clone(), codec);
            {
                let mut ms = self.shared.lock().expect("media");
                ms.audio_remote = Some(ra);
                ms.codec = Some(codec);
            }
            let _ = self.tx.send(Internal::SwitchedAudio(stream));
            return;
        }
        let _ = h.reply(StatusCode::NotAcceptableHere).await;
    }
}

#[allow(dead_code)]
fn _assert_send() {
    fn s<T: Send>() {}
    s::<Call>();
    s::<IncomingCall>();
    s::<SipService>();
    s::<AudioStream>();
    s::<T38Channel>();
}

/// Compile-time check: the public futures can be spawned on a multi-threaded runtime.
#[allow(dead_code)]
fn _assert_futures_send(svc: SipService, mut call: Call, cfg: SipConfig) {
    fn f<T: Send>(_: T) {}
    f(SipService::start(cfg, vec![]));
    f(svc.dial(DialRequest {
        account_id: String::new(),
        destination: String::new(),
        from_number: None,
        timeout_secs: 1,
    }));
    f(svc.set_accounts(vec![]));
    f(svc.shutdown());
    f(call.answer());
    f(call.request_t38());
    f(call.next_event());
    f(call.hangup());
}

#[allow(dead_code)]
fn _assert_reject_send(call: Call) {
    fn f<T: Send>(_: T) {}
    f(call.reject(486));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_contact_users() {
        let mk = |id: &str, user: &str| AccountConfig {
            id: id.into(),
            enabled: true,
            display_name: None,
            registrar: "fritz.box".into(),
            outbound_proxy: None,
            transport: Transport::Udp,
            username: user.into(),
            auth_username: None,
            password: String::new(),
            domain: None,
            register: true,
            register_expires: 300,
            codecs: vec![Codec::Pcma],
            t38: T38Mode::Accept,
            numbers: vec![],
        };
        let u = contact_users(&[mk("a", "620"), mk("b", "620"), mk("c", "621")]);
        assert_ne!(u[0], u[1]);
        assert!(u[0].starts_with("620-"));
        assert_eq!(u[2], "621");
    }

    #[test]
    fn caller_from_pai_and_from() {
        let r: Request = "INVITE sip:620@10.0.0.2 SIP/2.0\r\nVia: SIP/2.0/UDP 10.0.0.1;branch=z9hG4bK1\r\nFrom: \"Max\" <sip:0301234@fritz.box>;tag=1\r\nTo: <sip:4930999@fritz.box>\r\nCall-ID: x\r\nCSeq: 1 INVITE\r\nP-Asserted-Identity: \"Max M\" <sip:+49301234@fritz.box>\r\nContent-Length: 0\r\n\r\n"
            .try_into()
            .unwrap();
        let p = caller_party(&r);
        assert_eq!(p.number, "+49301234");
        assert_eq!(p.display_name.as_deref(), Some("Max M"));
        let r: Request = "INVITE sip:620@10.0.0.2 SIP/2.0\r\nVia: SIP/2.0/UDP 10.0.0.1;branch=z9hG4bK1\r\nFrom: \"Anonymous\" <sip:anonymous@anonymous.invalid>;tag=1\r\nTo: <sip:4930999@fritz.box>\r\nCall-ID: x\r\nCSeq: 1 INVITE\r\nContent-Length: 0\r\n\r\n"
            .try_into()
            .unwrap();
        let p = caller_party(&r);
        assert_eq!(p.number, "");
        assert_eq!(p.display_name, None);
    }
}
