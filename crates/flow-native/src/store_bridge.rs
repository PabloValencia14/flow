use flow_store::{LocalStore,Layout};
use flow_core::protocol::SyncEvent;
use serde::Deserialize;
use serde_json::{json,Value};
use std::path::PathBuf;
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct Request{
    operation:String,database:PathBuf,layout:String,
    #[serde(default)]entity:String,
    #[serde(default)]entity_id:String,
    #[serde(default)]mutation:String,
    #[serde(default)]payload:Value,
    #[serde(default)]events:Vec<SyncEvent>,
    #[serde(default)]ids:Vec<String>,
    #[serde(default)]key:String,
    #[serde(default)]value:String,
    filter:Option<String>,category:Option<String>,limit:Option<i64>,event_id:Option<String>,
    #[serde(default)]synced:bool,
    #[serde(default)]unsynced:bool,
    #[serde(default)]sequence:i64,
    #[serde(default)]sync:bool,
}
pub fn dispatch(input:Value)->Result<Value,String>{
    let req:Request=serde_json::from_value(input).map_err(|_|"invalid request".to_owned())?;
    let layout=match req.layout.as_str(){"windows"=>Layout::Windows,"android"=>Layout::Android,_=>return Err("invalid layout".into())};
    let mut store=LocalStore::open(&req.database,layout).map_err(|_|"database error".to_owned())?;
    let result=match req.operation.as_str(){
        "store_pending"=>store.pending_records(req.limit.unwrap_or(100)).map(|v|json!(v)),
        "store_history"=>store.history(req.filter.as_deref(),req.category.as_deref(),req.limit.unwrap_or(100)).map(|v|json!(v)),
        "store_dictionary"=>store.vocabulary(false,req.filter.as_deref()).map(|v|json!(v)),
        "store_snippets"=>store.vocabulary(true,req.filter.as_deref()).map(|v|json!(v)),
        "store_meetings"=>store.meeting_records(req.limit.unwrap_or(100),req.unsynced).map(|v|json!(v)),
        "store_enqueue"=>store.enqueue_with_id(&req.entity,&req.entity_id,&req.mutation,&req.payload,req.event_id.as_deref()).map(|v|json!(v)),
        "store_set_sequence"=>store.set_sequence(req.sequence).map(|()|json!(true)),
        "store_mark_meeting"=>store.mark_meeting(&req.entity_id,req.synced).map(|()|json!(true)),
        "store_save_and_enqueue_meeting"=>store.save_and_enqueue_meeting(&req.entity_id,&req.payload).map(|id|json!(id)),
        "store_save_meeting"=>store.save_meeting(&req.entity_id,&req.payload,req.synced).map(|()|json!(true)),
        "store_favorite"=>store.toggle_favorite(&req.entity_id).map(|()|json!(true)),
        "store_clear_history"=>store.clear_history().map(|()|json!(true)),
        "store_settings"=>store.settings().map(|v|json!(v)),
        "store_set_settings"=>store.set_settings(&req.payload,req.sync).map(|()|json!(true)),
        "store_remove_setting"=>store.remove_setting(&req.key).map(|()|json!(true)),
        "store_write"=>store.write_local(&req.entity,&req.entity_id,&req.mutation,&req.payload).map(|id|json!(id)),
        "store_apply"=>store.apply_events(&req.events).map(|seq|json!(seq)),
        "store_ack"=>store.acknowledge(&req.ids).map(|count|json!(count)),
        "store_sequence"=>store.sequence().map(|seq|json!(seq)),
        "store_stats"=>store.stats().map(|stats|json!(stats)),
        "store_setting"=>store.setting(&req.key).map(|value|json!(value)),
        "store_set_setting"=>store.set_setting(&req.key,&req.value).map(|()|json!(true)),
        _=>return Err("unknown store operation".into()),
    };
    result.map_err(|_|"database operation failed".to_owned())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn transaction_through_bridge(){
        let dir=tempfile::tempdir().unwrap();
        let db=dir.path().join("flow.db");
        let request=json!({"operation":"store_write","database":db,"layout":"windows","entity":"dictations","entityId":"one","mutation":"create","payload":{"text":"hola mundo"}});
        assert!(dispatch(request).unwrap().is_string());
        assert_eq!(dispatch(json!({"operation":"store_stats","database":db,"layout":"windows"})).unwrap()["totalWords"],2);
    }
}
