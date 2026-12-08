mod acme;
mod backup_schedule;
mod config;
mod dns;
mod encrypted_backup;
mod encrypted_schedule;
mod recovery;
mod routes;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
mod service;
mod tls_reload;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use rmail_storage::{LocalStore, doctor};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(
    name = "mailserver",
    version,
    about = "Blueberry Mail self-hosted mail server"
)]
struct Cli {
    #[arg(long, global = true, default_value = "./data")]
    data_dir: PathBuf,
    /// Require a verified DNS ownership challenge on the source account domain for external forwarding.
    #[arg(long, global = true)]
    require_verified_forwarding_domain: bool,
    /// Minimum severity for runtime diagnostics on standard error.
    #[arg(long, global = true, value_enum, default_value = "info")]
    log_level: config::LogLevel,
    /// Allow dashboard administrators to download full backups encrypted to this age public key.
    #[arg(long, global = true, value_name = "AGE_PUBLIC_KEY")]
    backup_recipient: Option<age::x25519::Recipient>,
    /// Encrypt scheduled backups to this age public key (CLI or dashboard schedules).
    #[arg(long, global = true, value_name = "AGE_PUBLIC_KEY")]
    scheduled_backup_recipient: Option<age::x25519::Recipient>,
    /// Create a daily online snapshot under backups/ at this UTC time.
    #[arg(long, global = true, value_name = "HH:MM", value_parser = backup_schedule::parse_time)]
    daily_backup_at: Option<chrono::NaiveTime>,
    /// Keep this many UTC calendar days of scheduled backups, including today.
    #[arg(long, global = true, requires = "daily_backup_at", value_name = "DAYS")]
    backup_retention_days: Option<std::num::NonZeroU32>,
    #[arg(long, global = true, value_name = "ADDRESS:PORT")]
    smtp_listen: Option<std::net::SocketAddr>,
    /// Local HTTPS dashboard address (default 127.0.0.1:8443 when no listener is specified).
    #[arg(long, global = true, value_name = "ADDRESS:PORT")]
    https_listen: Option<std::net::SocketAddr>,
    /// Enable remote HTTPS administration with an explicit TLS identity and one-time setup token.
    #[arg(long, global=true, requires_all=["https_listen","tls_identity"])]
    remote_dashboard: bool,
    /// Also serve the dashboard on loopback using its existing local TLS identity.
    #[arg(
        long,
        global = true,
        requires = "remote_dashboard",
        value_name = "PORT"
    )]
    local_dashboard_port: Option<u16>,
    /// Disable the default loopback dashboard.
    #[arg(long, global = true, conflicts_with = "https_listen")]
    no_dashboard: bool,
    #[arg(
        long,
        global = true,
        requires = "tls_identity",
        value_name = "ADDRESS:PORT"
    )]
    imap_listen: Option<std::net::SocketAddr>,
    #[arg(
        long,
        global = true,
        requires = "tls_identity",
        value_name = "ADDRESS:PORT"
    )]
    imaps_listen: Option<std::net::SocketAddr>,
    #[arg(
        long,
        global = true,
        requires = "tls_identity",
        value_name = "ADDRESS:PORT"
    )]
    submission_listen: Option<std::net::SocketAddr>,
    #[arg(
        long,
        global = true,
        requires = "tls_identity",
        value_name = "ADDRESS:PORT"
    )]
    submissions_listen: Option<std::net::SocketAddr>,
    #[arg(long, global = true)]
    relay_host: Option<String>,
    #[arg(long, global = true, value_name = "FILE")]
    delivery_routes: Option<PathBuf>,
    #[arg(long, global = true, default_value_t = 587, requires = "relay_host")]
    relay_port: u16,
    #[arg(long, global = true, requires = "relay_host")]
    relay_implicit_tls: bool,
    #[arg(long,global=true,requires_all=["relay_host","relay_password_file"])]
    relay_user: Option<String>,
    #[arg(long, global = true, requires = "relay_user")]
    relay_password_file: Option<PathBuf>,
    #[arg(long, global = true, default_value = "localhost")]
    hostname: String,
    /// Obtain and renew a certificate for --hostname. Public TCP 80 must reach this listener.
    #[arg(
        long,
        global = true,
        groups = ["tls_identity","acme_validation"],
        requires = "acme_agree_tos",
        value_name = "ADDRESS:PORT"
    )]
    acme_http_listen: Option<std::net::SocketAddr>,
    /// Use an executable DNS-01 adapter for certificate issuance and renewal.
    #[arg(long, global=true, groups=["tls_identity","acme_validation"], requires="acme_agree_tos", value_name="EXECUTABLE")]
    acme_dns_hook: Option<PathBuf>,
    /// Additional DNS hostname for the shared certificate. Repeat for each name.
    #[arg(
        long = "acme-name",
        global = true,
        requires = "acme_validation",
        value_name = "HOSTNAME"
    )]
    acme_names: Vec<String>,
    /// Agree to the selected Let's Encrypt subscriber agreement.
    #[arg(long, global = true, requires = "acme_validation")]
    acme_agree_tos: bool,
    /// Use the Let's Encrypt staging directory and separate credentials.
    #[arg(long, global = true, requires = "acme_validation")]
    acme_staging: bool,
    /// Use a persistent self-signed certificate for localhost container ports.
    #[arg(long, global = true, group = "tls_identity")]
    local_tls: bool,
    #[arg(long, global = true, requires = "tls_key", group = "tls_identity")]
    tls_cert: Option<PathBuf>,
    #[arg(long, global = true, requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}
impl Cli {
    fn dashboard_address(&self) -> Option<std::net::SocketAddr> {
        let mail_listeners = [
            self.smtp_listen,
            self.submission_listen,
            self.submissions_listen,
            self.imap_listen,
            self.imaps_listen,
        ];
        self.https_listen.or_else(|| {
            (!self.no_dashboard && mail_listeners.iter().all(Option::is_none))
                .then(|| (std::net::Ipv4Addr::LOCALHOST, 8443).into())
        })
    }
}
#[derive(Subcommand)]
enum Command {
    /// Manage the system service for this data directory.
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    Service {
        #[command(subcommand)]
        action: service::Action,
    },
    #[cfg(windows)]
    #[command(hide = true)]
    ServiceHost {
        name: String,
    },
    Run,
    Version,
    /// Show the running server’s listeners and default and per-domain delivery modes as JSON.
    Config,
    /// Validate outbound route settings and credential files, then print delivery modes.
    CheckRoutes,
    /// Connect to the selected SMTP relay over TLS and authenticate if configured.
    TestRelay {
        domain: Option<String>,
    },
    Doctor,
    /// Diagnose DNS publication for local mail domains.
    Dns {
        #[command(subcommand)]
        action: dns::Action,
    },
    /// Rebuild the mailbox search index from stored originals with the server stopped.
    RebuildSearch,
    /// Create a consistent snapshot directory or an age-encrypted archive.
    Backup {
        destination: PathBuf,
        /// Include only this domain and its mail accounts.
        #[arg(long, conflicts_with = "account")]
        domain: Option<String>,
        /// Include only this primary mailbox address.
        #[arg(long)]
        account: Option<String>,
        /// Write an encrypted tar.age archive for this age X25519 public key.
        #[arg(long)]
        recipient: Option<String>,
    },
    /// Create a new private backup identity file and print its public recipient.
    BackupKeygen {
        identity_file: PathBuf,
    },
    /// Check a snapshot checksum, database, originals and DKIM identities.
    VerifyBackup {
        source: PathBuf,
        /// Private identity file for an encrypted backup.
        #[arg(long)]
        identity: Option<PathBuf>,
    },
    /// Verify a snapshot and restore it into a new --data-dir.
    Restore {
        source: PathBuf,
        /// Private identity file for an encrypted backup.
        #[arg(long)]
        identity: Option<PathBuf>,
    },
    /// Check whether the server is running for this data directory.
    Status,
    /// Reset a local account password with the server stopped.
    ResetPassword {
        login: String,
        /// Read one UTF-8 password line from standard input.
        #[arg(long)]
        password_stdin: bool,
        /// Clear a lost authenticator during local account recovery.
        #[arg(long)]
        clear_two_factor: bool,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let matches = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::from(cli.log_level))
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();
    match execute(cli, &matches).await {
        Ok(status) => status,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}
async fn bind_listener(
    address: std::net::SocketAddr,
    option: &str,
) -> std::io::Result<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind(address)
        .await
        .map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("Cannot bind {option} at {address}: {error}"),
            )
        })
}

async fn execute(
    cli: Cli,
    _matches: &clap::ArgMatches,
) -> Result<ExitCode, Box<dyn std::error::Error + Send + Sync>> {
    let mut cli = cli;
    match cli.command.take().unwrap_or(Command::Run) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        Command::Service { action } => service::manage(action, &cli.data_dir, _matches)?,
        Command::Status => {
            let (description, code) = match rmail_system::server_status(&cli.data_dir)? {
                rmail_system::ServerStatus::Running => ("Running", 0),
                rmail_system::ServerStatus::Stopped => ("Stopped", 3),
                rmail_system::ServerStatus::Uninitialized => ("Uninitialized", 4),
            };
            println!("{description}");
            return Ok(ExitCode::from(code));
        }
        Command::TestRelay { domain } => {
            routes::load(&cli)?.test_relay(domain.as_deref()).await?;
            println!("Relay connection test passed");
        }
        Command::CheckRoutes => {
            let modes = routes::load(&cli)?.delivery_modes();
            println!("{}", serde_json::to_string_pretty(&modes)?);
        }
        Command::Config => {
            println!(
                "{}",
                serde_json::to_string_pretty(&config::RuntimeConfig::read(&cli.data_dir)?)?
            );
        }
        Command::Version => println!("Blueberry Mail {}", env!("CARGO_PKG_VERSION")),
        Command::ResetPassword {
            login,
            password_stdin,
            clear_two_factor,
        } => recovery::reset(&cli.data_dir, &login, password_stdin, clear_two_factor)?,
        Command::BackupKeygen { identity_file } => encrypted_backup::keygen(&identity_file)?,
        Command::Backup {
            destination,
            recipient,
            domain,
            account,
        } => {
            let scope = domain
                .as_deref()
                .map(rmail_storage::BackupScope::Domain)
                .or_else(|| account.as_deref().map(rmail_storage::BackupScope::Account));
            if let Some(recipient) = recipient {
                encrypted_backup::create(&cli.data_dir, &destination, &recipient, scope)?;
            } else if let Some(scope) = scope {
                rmail_storage::scoped_snapshot(&cli.data_dir, &destination, scope)?;
            } else {
                rmail_storage::backup(&cli.data_dir, &destination)?;
            }
            println!("Backup created at {}", destination.display());
        }
        Command::VerifyBackup { source, identity } => {
            encrypted_backup::with_snapshot(
                &source,
                identity.as_deref(),
                rmail_storage::verify_backup,
            )?;
            println!("Backup verified");
        }
        Command::Restore { source, identity } => {
            encrypted_backup::with_snapshot(&source, identity.as_deref(), |snapshot| {
                rmail_storage::restore(snapshot, &cli.data_dir)
            })?;
            println!("Restored to {}", cli.data_dir.display());
        }
        Command::RebuildSearch => {
            rmail_storage::rebuild_search(&cli.data_dir)?;
            println!("Mailbox search index rebuilt");
        }
        Command::Dns {
            action:
                dns::Action::Check {
                    domain,
                    mx,
                    policies,
                    reverse,
                },
        } => {
            return dns::check(cli.data_dir, domain, mx, policies, reverse).await;
        }
        Command::Dns {
            action: dns::Action::Ownership { domain },
        } => {
            return dns::ownership(cli.data_dir, domain).await;
        }
        Command::Dns {
            action: dns::Action::Export { domain },
        } => {
            dns::export(&cli.data_dir, &domain)?;
        }
        Command::Doctor => {
            let health = doctor(&cli.data_dir)?;
            println!(
                "Data directory: {}\nSchema version: {}\nTemporary files: {}\nOrphan files: {}\nDamaged originals: {}\nOriginals checked by size only (no stored SHA-256): {}",
                cli.data_dir.display(),
                health.schema,
                health.temporary_files,
                health.orphan_files,
                health.damaged_originals,
                health.size_only_originals
            );
            for domain in &health.invalid_dkim_domains {
                println!("DKIM signing key unavailable or invalid for {domain}");
            }
            if health.damaged_originals > 0 || !health.invalid_dkim_domains.is_empty() {
                return Err("Storage integrity check failed".into());
            }
        }
        #[cfg(windows)]
        Command::ServiceHost { name } => service::windows::dispatch(&name)?,
        Command::Run => run_server(cli, shutdown_signal()?, || Ok(())).await?,
    }
    Ok(ExitCode::SUCCESS)
}

async fn run_server(
    cli: Cli,
    stop: impl Future<Output = ()>,
    ready: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let outbound = std::sync::Arc::new(routes::load(&cli)?);
    let dashboard_address = cli.dashboard_address();
    let core = rmail_core::MailCore::new(LocalStore::start(&cli.data_dir)?)
        .require_verified_forwarding_domain(cli.require_verified_forwarding_domain);
    let manager = cli
        .acme_http_listen
        .map(acme::Validation::Http)
        .or_else(|| cli.acme_dns_hook.clone().map(acme::Validation::Dns))
        .map(|validation| {
            acme::Manager::new(
                &cli.data_dir,
                &cli.hostname,
                &cli.acme_names,
                validation,
                cli.acme_staging,
            )
        })
        .transpose()?;
    tokio::pin!(stop);
    let cert = if let Some(manager) = &manager {
        Some(tokio::select! {
            identity = manager.initial() => identity?,
            _ = &mut stop => return Ok(()),
        })
    } else if cli.tls_cert.is_none()
        && let Some(identity) = acme::enrollment::active(&cli.data_dir)?
    {
        Some(identity)
    } else if cli.local_tls {
        let identity = rmail_tls::LocalIdentity::load(&cli.data_dir.join("certificates"))?;
        tracing::info!(sha256=%identity.fingerprint,"Local TLS certificate fingerprint");
        Some(identity.certificate)
    } else {
        cli.tls_cert
            .as_deref()
            .zip(cli.tls_key.as_deref())
            .map(|(cert, key)| rmail_tls::Certificate::load(cert, key))
            .transpose()?
    };
    let mut web = Vec::new();
    if let Some(address) = dashboard_address {
        if !address.ip().is_loopback() && !cli.remote_dashboard {
            return Err("Local administration requires a loopback address".into());
        }
        let listener = bind_listener(address, "--https-listen").await?;
        let certificate = match &cert {
            Some(configured) => configured.clone(),
            None => {
                if ![
                    std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                    std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
                ]
                .contains(&address.ip())
                {
                    return Err(
                        "Supply a certificate for this loopback address, or use 127.0.0.1 or ::1"
                            .into(),
                    );
                }
                let identity = rmail_tls::LocalIdentity::load(&cli.data_dir.join("certificates"))?;
                tracing::info!(sha256=%identity.fingerprint,"Local dashboard certificate fingerprint");
                identity.certificate
            }
        };
        let access = if cli.remote_dashboard {
            let required = core.setup_required()?;
            let keys = cli.data_dir.join("keys");
            let access = rmail_web::SetupAccess::remote(&keys, required)?;
            if required {
                tracing::info!(file=%keys.join("remote-setup.token").display(),"Remote setup token available on server");
            }
            access
        } else {
            rmail_web::SetupAccess::local()
        };
        if let Some(port) = cli.local_dashboard_port {
            let local = bind_listener(
                (std::net::Ipv4Addr::LOCALHOST, port).into(),
                "--local-dashboard-port",
            )
            .await?;
            let identity = rmail_tls::LocalIdentity::load(&cli.data_dir.join("certificates"))?;
            web.push((local, identity.certificate, access.clone(), "Local"));
        }
        web.push((
            listener,
            certificate,
            access,
            if cli.remote_dashboard {
                "Remote"
            } else {
                "Local"
            },
        ));
    }
    let mut clients = rmail_web::ClientListeners::default();
    if let Some(recipient) = cli.backup_recipient.clone() {
        let data = cli.data_dir.clone();
        clients.encrypted_export = Some(std::sync::Arc::new(move |scope| {
            encrypted_backup::download(&data, &recipient, scope).map_err(|e| {
                e.downcast::<rmail_core::Error>()
                    .map(|e| *e)
                    .unwrap_or(rmail_core::Error::Storage)
            })
        }));
    }
    let mut listeners = Vec::new();
    if let Some(address) = cli.smtp_listen {
        let listener = bind_listener(address, "--smtp-listen").await?;
        clients.inbound(listener.local_addr()?);
        listeners.push((listener, rmail_smtp::ListenerMode::Inbound(cert.clone())));
    }
    for (address, implicit_tls) in [
        (cli.submission_listen, false),
        (cli.submissions_listen, true),
    ] {
        if let Some(address) = address {
            let certificate = cert
                .clone()
                .ok_or("Submission requires a TLS certificate")?;
            let option = if implicit_tls {
                "--submissions-listen"
            } else {
                "--submission-listen"
            };
            let listener = bind_listener(address, option).await?;
            clients.submission(listener.local_addr()?, implicit_tls);
            listeners.push((
                listener,
                rmail_smtp::ListenerMode::Submission {
                    certificate,
                    implicit_tls,
                },
            ));
        }
    }
    let mut imap = Vec::new();
    for (address, implicit) in [(cli.imap_listen, false), (cli.imaps_listen, true)] {
        if let Some(address) = address {
            let option = if implicit {
                "--imaps-listen"
            } else {
                "--imap-listen"
            };
            let listener = bind_listener(address, option).await?;
            clients.imap(listener.local_addr()?, implicit);
            imap.push((
                listener,
                cert.clone().ok_or("IMAP requires a certificate")?,
                implicit,
            ));
        }
    }
    if !imap.is_empty() || !listeners.is_empty() {
        clients.mail_certificate = cert.clone();
    }
    let (closing, _) = tokio::sync::watch::channel(false);
    let mut tasks = tokio::task::JoinSet::new();
    let mut config = config::RuntimeConfig {
        hostname: cli.hostname.clone(),
        require_verified_forwarding_domain: cli.require_verified_forwarding_domain,
        dashboard_enrollment: manager.is_none()
            && cli.tls_cert.is_none()
            && (!web.is_empty() || cert.is_some()),
        log_level: cli.log_level,
        acme: manager.as_ref().map(|manager| config::AcmeConfig {
            http_challenge_address: cli.acme_http_listen,
            staging: cli.acme_staging,
            hostnames: manager.hostnames().to_vec(),
        }),
        delivery: outbound.delivery_modes(),
        scheduled_backup_recipient: cli
            .scheduled_backup_recipient
            .as_ref()
            .map(ToString::to_string),
        backup_retention_days: cli.backup_retention_days,
        daily_backup_at_utc: cli.daily_backup_at.map(|at| at.format("%H:%M").to_string()),
        listeners: Vec::new(),
    };
    for (listener, _, _, _) in &web {
        config.listener("https", listener.local_addr()?);
    }
    for (listener, _, implicit) in &imap {
        config.listener(
            if *implicit { "imaps" } else { "imap_starttls" },
            listener.local_addr()?,
        );
    }
    for (listener, mode) in &listeners {
        let protocol = match mode {
            rmail_smtp::ListenerMode::Inbound(None) => "smtp",
            rmail_smtp::ListenerMode::Inbound(Some(_)) => "smtp_starttls",
            rmail_smtp::ListenerMode::Submission {
                implicit_tls: true, ..
            } => "submissions",
            rmail_smtp::ListenerMode::Submission {
                implicit_tls: false,
                ..
            } => "submission_starttls",
        };
        config.listener(protocol, listener.local_addr()?);
    }
    config.publish(&cli.data_dir)?;
    clients.outbound = Some(outbound.clone());
    clients.delivery = std::sync::Arc::new(config.delivery);
    let _runtime = rmail_system::RunningServer::mark(&cli.data_dir)?;
    if manager.is_none()
        && cli.tls_cert.is_none()
        && let Some(identity) = cert
            .clone()
            .or_else(|| web.last().map(|(_, cert, _, _)| cert.clone()))
    {
        let enrollment = acme::enrollment::Enrollment::open(&cli.data_dir, &mut clients)?;
        let (status, feed) = tokio::sync::watch::channel(None);
        clients.dashboard_acme = Some(feed);
        tasks.spawn(enrollment.run(identity, status, closing.subscribe()));
    }
    if let (Some(manager), Some(identity), Some(settings)) = (manager, cert.clone(), config.acme) {
        let (status, feed) = tokio::sync::watch::channel(rmail_tls::RenewalState::Scheduled {
            at: acme::renewal_time(&identity.validity()?),
        });
        clients.acme = Some((settings.into(), feed));
        tasks.spawn(manager.renew(identity, status, closing.subscribe()));
    }
    if let (Some(identity), Some(chain), Some(key)) = (cert, cli.tls_cert, cli.tls_key) {
        tasks.spawn(tls_reload::watch_files(
            identity,
            chain,
            key,
            closing.subscribe(),
        ));
    }
    use chrono::Timelike;
    clients.scheduled_backup_recipient = config.scheduled_backup_recipient.clone();
    clients.cli_backup_schedule = cli.daily_backup_at.map(|at| rmail_core::BackupSchedule {
        minute_utc: (at.num_seconds_from_midnight() / 60) as u16,
        retention_days: cli.backup_retention_days,
    });
    let (backup_status, feed) = tokio::sync::watch::channel(rmail_core::BackupActivity::default());
    clients.backup_activity = Some(feed);
    tasks.spawn(backup_schedule::run(
        cli.data_dir.clone(),
        core.clone(),
        clients.cli_backup_schedule,
        cli.scheduled_backup_recipient.clone(),
        backup_status,
        closing.subscribe(),
    ));
    tasks.spawn(rmail_dns::scheduler::run(core.clone(), closing.subscribe()));
    tasks.spawn(rmail_queue::run(
        core.clone(),
        outbound,
        closing.subscribe(),
    ));
    if !web.is_empty() {
        let metrics = core.clone();
        let mut stop = closing.subscribe();
        tasks.spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => {
                        metrics.sample_process_cpu();
                    }
                    _ = stop.changed() => return Ok(()),
                }
            }
        });
    }
    for (listener, certificate, access, scope) in web {
        tracing::info!(address=%listener.local_addr()?,url=%format_args!("https://{}/",listener.local_addr()?), "{scope} HTTPS listener bound");
        let mut stop = closing.subscribe();
        tasks.spawn(rmail_web::serve_configured(
            listener,
            core.clone(),
            certificate,
            access,
            clients.clone(),
            async move {
                let _ = stop.changed().await;
            },
        ));
    }
    for (listener, certificate, implicit) in imap {
        tracing::info!(address=%listener.local_addr()?,"IMAP listener bound");
        let mut stop = closing.subscribe();
        tasks.spawn(rmail_imap::serve(
            listener,
            core.clone(),
            certificate,
            implicit,
            async move {
                let _ = stop.changed().await;
            },
        ));
    }
    for (listener, mode) in listeners {
        let label = match &mode {
            rmail_smtp::ListenerMode::Inbound(_) => "Mail",
            rmail_smtp::ListenerMode::Submission { .. } => "Submission",
        };
        tracing::info!(address=%listener.local_addr()?, "{label} listener bound");
        let mut shutdown = closing.subscribe();
        tasks.spawn(rmail_smtp::serve(
            listener,
            core.clone(),
            cli.hostname.clone(),
            mode,
            async move {
                let _ = shutdown.changed().await;
            },
        ));
    }
    ready()?;
    let result = tokio::select! {_=stop=>Ok(()),Some(result)=tasks.join_next()=>result?};
    closing.send_replace(true);
    while let Some(task) = tasks.join_next().await {
        task??;
    }
    result?;
    tracing::info!("Shutting down");
    Ok(())
}

fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    Ok(async move {
        #[cfg(unix)]
        tokio::select! { _ = tokio::signal::ctrl_c()=>{}, _=terminate.recv()=>{} }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    })
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn remote_dashboard_requires_an_explicit_listener_and_certificate() {
        assert!(Cli::try_parse_from(["mailserver", "--remote-dashboard"]).is_err());
        assert!(
            Cli::try_parse_from([
                "mailserver",
                "--remote-dashboard",
                "--https-listen",
                "127.0.0.1:0"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "mailserver",
                "--remote-dashboard",
                "--tls-cert",
                "chain.pem",
                "--tls-key",
                "key.pem"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "mailserver",
                "--remote-dashboard",
                "--https-listen",
                "0.0.0.0:8443",
                "--tls-cert",
                "chain.pem",
                "--tls-key",
                "key.pem"
            ])
            .is_ok()
        );
    }

    #[test]
    fn local_tls_and_configured_keys_are_mutually_exclusive() {
        let args = [
            "mailserver",
            "--remote-dashboard",
            "--https-listen",
            "0.0.0.0:8443",
            "--imaps-listen",
            "0.0.0.0:1993",
            "--local-tls",
        ];
        assert!(Cli::try_parse_from(args).unwrap().local_tls);
        assert!(
            Cli::try_parse_from(
                args.into_iter()
                    .chain(["--tls-cert", "cert", "--tls-key", "key"])
            )
            .is_err()
        );
    }

    #[test]
    fn managed_tls_requires_one_challenge_and_explicit_terms() {
        let dns = ["mailserver", "--acme-dns-hook", "dns-adapter"];
        assert!(Cli::try_parse_from(dns).is_err());
        let managed = dns.into_iter().chain(["--acme-agree-tos"]);
        assert!(
            Cli::try_parse_from(managed.clone().chain(["--acme-name", "mail.example.test"]))
                .is_ok()
        );
        assert!(
            Cli::try_parse_from(
                managed
                    .clone()
                    .chain(["--acme-http-listen", "127.0.0.1:8080"])
            )
            .is_err()
        );
        assert!(Cli::try_parse_from(managed.chain(["--local-tls"])).is_err());
        assert!(Cli::try_parse_from(["mailserver", "--acme-staging"]).is_err());
    }

    #[test]
    fn default_dashboard_respects_explicit_listeners() {
        let address = |args: &[&str]| Cli::try_parse_from(args).unwrap().dashboard_address();
        assert_eq!(
            address(&["mailserver"]).unwrap().to_string(),
            "127.0.0.1:8443"
        );
        assert_eq!(address(&["mailserver", "run", "--no-dashboard"]), None);
        assert_eq!(
            address(&["mailserver", "run", "--smtp-listen", "127.0.0.1:0"]),
            None
        );
        assert_eq!(
            address(&["mailserver", "run", "--https-listen", "[::1]:0"])
                .unwrap()
                .to_string(),
            "[::1]:0"
        );
    }
}
