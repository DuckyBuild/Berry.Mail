//! Native Windows Service Control Manager installation and runtime.
use super::{Action, program_arguments};
use clap::{ArgMatches, Parser};
use std::{
    ffi::{OsStr, OsString},
    io,
    path::Path,
    time::{Duration, Instant},
};
use windows_service::{
    define_windows_service,
    service::{
        Service, ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl,
        ServiceExitCode, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

pub(super) fn manage(
    action: Action,
    data: &Path,
    name: &str,
    matches: &ArgMatches,
) -> io::Result<()> {
    let mut access = ServiceManagerAccess::CONNECT;
    if matches!(action, Action::Install) {
        access |= ServiceManagerAccess::CREATE_SERVICE;
    }
    let manager = ServiceManager::local_computer(None::<&str>, access).map_err(io::Error::other)?;
    if matches!(action, Action::Install) {
        let exe = std::env::current_exe()?;
        let arguments = program_arguments(&exe, data, matches)?;
        let identity = format!(r"NT SERVICE\{name}");
        let mut launch_arguments = vec![OsString::from("service-host"), name.into()];
        launch_arguments.extend(arguments.into_iter().skip(2).map(OsString::from));
        let info = ServiceInfo {
            name: name.into(),
            display_name: format!("Blueberry Mail ({})", data.display()).into(),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: exe,
            launch_arguments,
            dependencies: vec![],
            account_name: Some(identity.clone().into()),
            account_password: None,
        };
        manager
            .create_service(&info, ServiceAccess::QUERY_STATUS)
            .map_err(io::Error::other)?;
        println!(
            "Installed {name}\nService account: {identity}\nData directory: {}",
            data.display()
        );
        return Ok(());
    }
    let access = match action {
        Action::Start => ServiceAccess::START,
        Action::Stop => ServiceAccess::STOP,
        Action::Uninstall => ServiceAccess::STOP | ServiceAccess::DELETE,
        Action::Install => unreachable!(),
    };
    let service = manager
        .open_service(name, access | ServiceAccess::QUERY_STATUS)
        .map_err(io::Error::other)?;
    let state = service
        .query_status()
        .map_err(io::Error::other)?
        .current_state;
    if matches!(action, Action::Start) {
        if state == ServiceState::StopPending {
            wait_for(&service, &[ServiceState::Stopped])?;
        }
        if matches!(state, ServiceState::Stopped | ServiceState::StopPending) {
            service.start::<&OsStr>(&[]).map_err(io::Error::other)?;
        }
        wait_for(&service, &[ServiceState::Running])?;
    } else {
        let state = if state == ServiceState::StartPending {
            wait_for(
                &service,
                &[
                    ServiceState::Running,
                    ServiceState::Stopped,
                    ServiceState::StopPending,
                ],
            )?
        } else {
            state
        };
        if !matches!(state, ServiceState::Stopped | ServiceState::StopPending) {
            service.stop().map_err(io::Error::other)?;
        }
        wait_for(&service, &[ServiceState::Stopped])?;
        if matches!(action, Action::Uninstall) {
            service.delete().map_err(io::Error::other)?;
        }
    }
    println!("Service command completed for {name}");
    Ok(())
}

fn wait_for(service: &Service, expected: &[ServiceState]) -> io::Result<ServiceState> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let status = service.query_status().map_err(io::Error::other)?;
        if expected.contains(&status.current_state) {
            return Ok(status.current_state);
        }
        if status.current_state == ServiceState::Stopped {
            return Err(io::Error::other(format!(
                "Service stopped: {:?}",
                status.exit_code
            )));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Service state change timed out",
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

define_windows_service!(service_entry, service_main);

pub(crate) fn dispatch(name: &str) -> io::Result<()> {
    service_dispatcher::start(name, service_entry).map_err(io::Error::other)
}

fn status(state: ServiceState, exit_code: u32) -> ServiceStatus {
    let pending = matches!(
        state,
        ServiceState::StartPending | ServiceState::StopPending
    );
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: ServiceExitCode::Win32(exit_code),
        checkpoint: u32::from(pending),
        wait_hint: if pending {
            Duration::from_secs(120)
        } else {
            Duration::ZERO
        },
        process_id: None,
    }
}

fn service_main(arguments: Vec<OsString>) {
    let Some(name) = arguments.first() else {
        return;
    };
    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    let Ok(handle) = service_control_handler::register(name, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            stop.send_replace(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) else {
        return;
    };
    let publish = |state| {
        handle
            .set_service_status(status(state, 0))
            .map_err(io::Error::other)
    };
    let mut run = || -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        publish(ServiceState::StartPending)?;
        let cli = crate::Cli::try_parse()?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(crate::run_server(
                cli,
                async {
                    let _ = stopped.changed().await;
                    let _ = publish(ServiceState::StopPending);
                },
                || publish(ServiceState::Running),
            ))
    };
    let code = match run() {
        Ok(()) => 0,
        Err(error) => {
            tracing::error!(%error, "Windows service failed");
            1
        }
    };
    let _ = handle.set_service_status(status(ServiceState::Stopped, code));
}
