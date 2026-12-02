use std::{ffi::OsString,sync::OnceLock,time::Duration};
use windows_service::{define_windows_service,service_dispatcher,service::{ServiceControl,ServiceControlAccept,ServiceExitCode,ServiceState,ServiceStatus,ServiceType},service_control_handler::{self,ServiceControlHandlerResult}};
static NAME:OnceLock<String>=OnceLock::new();
define_windows_service!(ffi_service_main,service_main);
pub fn dispatch(name:&str)->anyhow::Result<()>{
    NAME.set(name.to_owned()).map_err(|_|anyhow::anyhow!("service already initialized"))?;
    service_dispatcher::start(name,ffi_service_main)?;
    Ok(())
}
fn service_main(_:Vec<OsString>){if let Err(e)=run(){eprintln!("FlowHub service: {e}");}}
fn status(state:ServiceState,exit:u32)->ServiceStatus{
    let pending=matches!(state,ServiceState::StartPending|ServiceState::StopPending);
    ServiceStatus{service_type:ServiceType::OWN_PROCESS,current_state:state,
        controls_accepted:if state==ServiceState::Running{ServiceControlAccept::STOP|ServiceControlAccept::SHUTDOWN}else{ServiceControlAccept::empty()},
        exit_code:ServiceExitCode::Win32(exit),checkpoint:if pending{1}else{0},
        wait_hint:if pending{Duration::from_secs(30)}else{Duration::ZERO},process_id:None}
}
fn run()->anyhow::Result<()>{
    let (tx,mut rx)=tokio::sync::watch::channel(false);
    let handler=service_control_handler::register(NAME.get().expect("service name"),move|control|match control{
        ServiceControl::Stop|ServiceControl::Shutdown=>{let _=tx.send(true);ServiceControlHandlerResult::NoError}
        ServiceControl::Interrogate=>ServiceControlHandlerResult::NoError,
        _=>ServiceControlHandlerResult::NotImplemented
    })?;
    handler.set_service_status(status(ServiceState::StartPending,0))?;
    let result=(||->anyhow::Result<()>{
        let rt=tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
        rt.block_on(super::serve(async move{
            if !*rx.borrow(){let _=rx.changed().await;}
            let _=handler.set_service_status(status(ServiceState::StopPending,0));
        },||{handler.set_service_status(status(ServiceState::Running,0))?;Ok(())}))
    })();
    handler.set_service_status(status(ServiceState::Stopped,if result.is_ok(){0}else{1}))?;
    result
}
