//! The visitor's half of [`Home`]: reading a code, taking the key it is given
//! and finding the computer again. A visitor is a phone or another computer.
use crate::{
    home::{ADDRESSES, Home, NAME, PREFIX, address, hex},
    link::{Claim, Grant, Scope},
};
use anyhow::{Context, Result, bail, ensure};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};
use rustls::{
    client::verify_server_name,
    pki_types::{CertificateDer, ServerName},
    server::ParsedCertificate,
};
use std::{
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    sync::mpsc,
    time::Duration,
};

const PATIENCE: Duration = Duration::from_millis(2500);

impl Home {
    /// `near` also takes this same computer, for tests and the simulator.
    /// Previously saved phone fleets contain one encoded link per computer.
    pub fn pair_fields(raw: &str) -> Option<&str> {
        raw.strip_prefix(PREFIX)
            .or_else(|| raw.strip_prefix("boocode://pair#3~"))
    }

    pub fn parse(raw: &str, near: bool) -> Result<Self> {
        let raw = raw.trim();
        ensure!(raw.len() <= 2048, "This code is too long");
        let fields: Vec<&str> = Self::pair_fields(raw)
            .context("Expected a CozyCode pairing code")?
            .split('~')
            .take(8)
            .collect();
        let [scope, workspace, secret, port, certificate, name, addresses] = fields.as_slice()
        else {
            bail!("This code is incomplete")
        };
        let home = Self {
            scope: Scope::parse(scope)?,
            workspace: (*workspace).into(),
            secret: (*secret).into(),
            port: port.parse()?,
            certificate: (*certificate).into(),
            name: (*name).into(),
            addresses: addresses.split(',').take(9).map(Into::into).collect(),
        };
        home.validate(near)?;
        Ok(home)
    }

    /// Older pairings keep the certificate issued before the rename. Select
    /// its DNS name locally. The handshake still verifies the pinned certificate.
    pub fn server_name(&self) -> &'static str {
        const LEGACY: &str = "computer.boocode.internal";
        if self.certificate.len() <= 850
            && let Ok(bytes) = BASE64_URL_SAFE_NO_PAD.decode(&self.certificate)
            && let Ok(cert) = ParsedCertificate::try_from(&CertificateDer::from(bytes))
            && let Ok(name) = ServerName::try_from(LEGACY)
            && verify_server_name(&cert, &name).is_ok()
        {
            return LEGACY;
        }
        NAME
    }

    pub fn origin(&self) -> String {
        format!("https://{}:{}", self.server_name(), self.port)
    }

    pub fn claim(&self) -> Claim {
        Claim {
            scope: self.scope,
            workspace: self.workspace.clone(),
        }
    }

    pub fn accept(&mut self, grant: Grant) -> Result<()> {
        ensure!(
            grant.claim.workspace == self.workspace
                && grant.claim.scope == self.scope
                && grant.key != self.secret
                && hex(&grant.key, 64),
            "Unexpected pairing response"
        );
        self.secret = grant.key;
        Ok(())
    }

    /// The first address that answers. All are tried at once, because a phone
    /// away from home waits long for one it cannot reach.
    pub fn reach(&self, near: bool) -> Result<SocketAddr> {
        let (found, answer) = mpsc::channel();
        for host in self.addresses.iter().take(ADDRESSES) {
            let (host, found, port) = (host.clone(), found.clone(), self.port);
            std::thread::Builder::new()
                .name("reach".into())
                .spawn(move || {
                    let Ok(all) = (host.as_str(), port).to_socket_addrs() else {
                        return;
                    };
                    for at in all.take(4).filter(|a| address(&a.ip().to_string(), near)) {
                        if TcpStream::connect_timeout(&at, PATIENCE).is_ok() {
                            let _first = found.send(at);
                            return;
                        }
                    }
                })?;
        }
        drop(found);
        answer
            .recv_timeout(PATIENCE.saturating_mul(2))
            .ok()
            .context("Your computer does not answer")
    }
}
