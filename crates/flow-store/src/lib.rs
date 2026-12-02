//! Compatibility layer for the existing Windows and Android database schemas.
//! Does not change the Android user_version or seed/overwrite user preferences.
use anyhow::{bail,Result};
use chrono::{DateTime, Utc, Local, NaiveDate};
use flow_core::protocol::*;
use rusqlite::{Connection,OptionalExtension,Transaction,TransactionBehavior,params};
use serde::Serialize;
use serde_json::{Value,json};
use std::{path::Path, time::Duration};
use uuid::Uuid;
pub mod sync;
mod client_queries;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Layout{Windows,Android}
pub struct LocalStore{conn:Connection,layout:Layout}
fn now()->String{Utc::now().to_rfc3339()}
fn string<'a>(v:&'a Value,k:&str)->Option<&'a str>{v.get(k).and_then(Value::as_str).filter(|s|!s.trim().is_empty())}
fn number(v:&Value,k:&str)->Option<f64>{v.get(k).and_then(|v|v.as_f64().or_else(||v.as_str()?.parse().ok()))}
fn time_ms(v:&Value,k:&str)->i64{v.get(k).and_then(|v|v.as_i64().or_else(||{let s=v.as_str()?;s.parse().ok().or_else(||DateTime::parse_from_rfc3339(s).ok().map(|d|d.timestamp_millis()))})).unwrap_or_else(||Utc::now().timestamp_millis())}
fn date(v:&Value,k:&str)->String{let ms=time_ms(v,k);DateTime::from_timestamp_millis(ms).unwrap_or_else(Utc::now).to_rfc3339()}
fn array(v:&Value,k:&str)->String{v.get(k).filter(|x|x.is_array()).cloned().unwrap_or_else(||json!([])).to_string()}
pub fn syncable_setting(key:&str)->bool{key.starts_with("correction_")||key.starts_with("style_")}
fn safe_payload(entity:&str,id:&str,payload:&Value)->bool{
    match entity{"settings"=>syncable_setting(string(payload,"key").unwrap_or(id)),"dictations"|"meetings"|"dictionary"|"snippets"=>true,_=>false}
}
impl LocalStore{
    pub fn open(path:&Path,layout:Layout)->Result<Self>{
        if let Some(p)=path.parent().filter(|p|!p.as_os_str().is_empty()){std::fs::create_dir_all(p)?;}
        let conn=Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let wrong=match layout{Layout::Windows=>"dictations",Layout::Android=>"dictations_history"};
        if conn.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",[wrong],|r|r.get::<_,i64>(0)).optional()?.is_some(){bail!("wrong client database layout")}
        conn.execute_batch(match layout{Layout::Windows=>include_str!("windows.sql"),Layout::Android=>include_str!("android.sql")})?;
        if layout==Layout::Android{
            let mut s=conn.prepare("PRAGMA table_info(meetings)")?;
            let cols=s.query_map([],|r|r.get::<_,String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for (name,ty) in [("segments_json","TEXT NOT NULL DEFAULT '[]'"),("audio_path","TEXT"),("audio_asset_id","TEXT"),("audio_file_name","TEXT"),("audio_sha256","TEXT")]{if !cols.iter().any(|c|c==name){conn.execute_batch(&format!("ALTER TABLE meetings ADD COLUMN {name} {ty}"))?;}}
        }
        Ok(Self{conn,layout})
    }
    pub fn enqueue(&self,entity:&str,id:&str,operation:&str,payload:&Value)->Result<String>{
        if !safe_payload(entity,id,payload){bail!("non-syncable entity or preference")}
        let eid=Uuid::new_v4().to_string();
        enqueue(&self.conn,self.layout,&eid,entity,id,operation,payload)?;
        Ok(eid)
    }
    pub fn pending(&self,limit:i64)->Result<Vec<SyncOperationRequest>>{
        let mut s=self.conn.prepare("SELECT event_id,entity,entity_id,operation,payload_json FROM sync_outbox ORDER BY created_at,rowid LIMIT ?1")?;
        let rows=s.query_map([limit.clamp(1,500)],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter().map(|(eid,entity,entity_id,operation,p)|Ok(SyncOperationRequest{event_id:Some(eid),entity,entity_id,operation,payload:serde_json::from_str(&p)?})).collect()
    }
    pub fn acknowledge(&mut self,ids:&[String])->Result<usize>{
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut count=0;for id in ids{count+=tx.execute("DELETE FROM sync_outbox WHERE event_id=?1",[id])?;}
        tx.commit()?;Ok(count)
    }
    pub fn sequence(&self)->Result<i64>{sequence(&self.conn)}
    pub fn setting(&self,key:&str)->Result<Option<String>>{Ok(self.conn.query_row("SELECT value FROM app_settings WHERE key=?1",[key],|r|r.get(0)).optional()?)}
    pub fn set_setting(&mut self,key:&str,value:&str)->Result<()>{
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO app_settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,value])?;
        if syncable_setting(key){enqueue(&tx,self.layout,&Uuid::new_v4().to_string(),"settings",key,"upsert",&json!({"key":key,"value":value}))?;}
        tx.commit()?;Ok(())
    }
    // Local write and outbox are committed together, preventing unsynced writes after a crash.
    pub fn write_local(&mut self,entity:&str,id:&str,operation:&str,payload:&Value)->Result<String>{
        if !safe_payload(entity,id,payload)||!matches!(operation,"create"|"upsert"|"delete"){bail!("invalid local operation")}
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        apply(&tx,self.layout,entity,id,operation,payload,false)?;
        let eid=Uuid::new_v4().to_string();
        enqueue(&tx,self.layout,&eid,entity,id,operation,payload)?;
        tx.commit()?;Ok(eid)
    }
    // Advance the cursor only in the same transaction as the applied remote changes.
    pub fn apply_events(&mut self,events:&[SyncEvent])->Result<i64>{
        if events.windows(2).any(|pair|pair[0].server_seq>=pair[1].server_seq){bail!("unordered sync events")}
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut seq=sequence(&tx)?;
        for e in events{
            if e.server_seq<=seq{continue}
            // Sequence gaps are valid after INSERT OR IGNORE; callers must fetch ordered REST pages.
            apply(&tx,self.layout,&e.entity,&e.entity_id,&e.operation,&e.payload,true)?;
            seq=e.server_seq;
        }
        tx.execute("INSERT INTO sync_state(key,value) VALUES ('server_seq',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[seq.to_string()])?;
        tx.commit()?;Ok(seq)
    }
    pub fn stats(&self)->Result<Statistics>{
        let (table,duration,words,day)=match self.layout{
            Layout::Windows=>("dictations_history","COALESCE(duration_seconds,0)","COALESCE(word_count,0)","date(created_at,'localtime')"),
            Layout::Android=>("dictations","duration_ms / 1000.0","text","date(created_at / 1000,'unixepoch','localtime')")
        };
        let mut s=self.conn.prepare(&format!("SELECT {duration},{words},{day} FROM {table}"))?;
        let mut rows=s.query([])?;let mut total=0i64;let mut today_words=0i64;let mut seconds=0.0;let mut count=0;let today=Local::now().date_naive();let mut dates=std::collections::BTreeSet::new();
        while let Some(r)=rows.next()?{let duration:f64=r.get(0)?;let words=if self.layout==Layout::Windows{r.get::<_,i64>(1)?}else{r.get::<_,String>(1)?.split_whitespace().count() as i64};let day=r.get::<_,Option<String>>(2)?.and_then(|d|NaiveDate::parse_from_str(&d,"%Y-%m-%d").ok());total+=words;seconds+=duration;count+=1;if let Some(d)=day{if d==today{today_words+=words}dates.insert(d);}}
        let mut expected=if dates.contains(&today){today}else{today.pred_opt().unwrap_or(today)};let mut streak=0;while dates.contains(&expected){streak+=1;match expected.pred_opt(){Some(d)=>expected=d,None=>break}}
        Ok(Statistics{total_words:total,words_today:today_words,total_duration_seconds:seconds,total_dictations:count,day_streak:streak,average_wpm:if seconds>0.0{(total as f64/seconds*60.0).round_ties_even() as i64}else{0},minutes_saved:((total as f64/40.0-seconds/60.0)*10.0).round_ties_even().max(0.0)/10.0})
    }
}
#[derive(Debug,Serialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Statistics{pub total_words:i64,pub words_today:i64,pub total_duration_seconds:f64,pub total_dictations:i64,pub day_streak:i64,pub average_wpm:i64,pub minutes_saved:f64}
fn enqueue(c:&Connection,layout:Layout,eid:&str,entity:&str,id:&str,op:&str,p:&Value)->Result<()>{
    let created=match layout{Layout::Windows=>now(),Layout::Android=>Utc::now().timestamp_millis().to_string()};
    let mut p=p.clone();
    if let Some(obj)=p.as_object_mut(){for key in ["audioPath","audio_path","audio","wav","apiKey","token","groqApiKey","flowhubAppToken"]{obj.remove(key);}}
    c.execute("INSERT INTO sync_outbox(event_id,entity,entity_id,operation,payload_json,created_at) VALUES (?1,?2,?3,?4,?5,?6)",params![eid,entity,id,op,p.to_string(),created])?;Ok(())
}
fn sequence(c:&Connection)->Result<i64>{Ok(c.query_row("SELECT value FROM sync_state WHERE key='server_seq'",[],|r|r.get::<_,String>(0)).optional()?.and_then(|s|s.parse().ok()).unwrap_or(0))}
fn apply(c:&Transaction<'_>,layout:Layout,entity:&str,id:&str,op:&str,p:&Value,remote:bool)->Result<()>{
    if id.trim().is_empty()||!safe_payload(entity,id,p){return Ok(())}
    let key=string(p,"key").unwrap_or(id);
    let dictations=if layout==Layout::Windows{"dictations_history"}else{"dictations"};
    if op.eq_ignore_ascii_case("delete"){
        let table=match entity{"dictations"=>dictations,"meetings"=>"meetings","dictionary"=>"dictionary_entries","snippets"=>"snippets","settings"=>"app_settings",_=>return Ok(())};
        c.execute(&format!("DELETE FROM {table} WHERE {}=?1",if entity=="settings"{"key"}else{"id"}),[if entity=="settings"{key}else{id}])?;return Ok(())
    }
    if !op.eq_ignore_ascii_case("create")&&!op.eq_ignore_ascii_case("upsert"){return Ok(())}
    let text=string(p,"text").unwrap_or("");
    let duration=number(p,"durationSeconds").map(|n|n*1000.0).or_else(||number(p,"durationMs")).unwrap_or(0.0).max(0.0);
    let favorite=p.get("favorite").and_then(Value::as_bool).unwrap_or(false) as i64;
    let created=if layout==Layout::Windows{rusqlite::types::Value::Text(date(p,"createdAt"))}else{rusqlite::types::Value::Integer(time_ms(p,"createdAt"))};
    match entity{
        "settings"=>{if let Some(v)=p.get("value").and_then(|v|v.as_str().map(str::to_owned).or_else(||if v.is_boolean()||v.is_number(){Some(v.to_string())}else{None})){c.execute("INSERT INTO app_settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,v])?;}}
        "dictionary"=>{c.execute("INSERT INTO dictionary_entries(id,word,replacement,category,created_at) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET word=excluded.word,replacement=excluded.replacement,category=excluded.category,created_at=excluded.created_at",params![id,string(p,"word").unwrap_or(""),string(p,"replacement"),string(p,"category").unwrap_or("General"),created])?;}
        "snippets"=>{c.execute("INSERT INTO snippets(id,trigger,expansion,category,created_at) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET trigger=excluded.trigger,expansion=excluded.expansion,category=excluded.category,created_at=excluded.created_at",params![id,string(p,"trigger").unwrap_or(""),string(p,"expansion").unwrap_or(""),string(p,"category").unwrap_or("General"),created])?;}
        "dictations" if layout==Layout::Windows=>{c.execute("INSERT INTO dictations_history(id,text,raw_transcript,duration_seconds,word_count,created_at,app_name,is_favorite) VALUES (?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET text=excluded.text,raw_transcript=excluded.raw_transcript,duration_seconds=excluded.duration_seconds,word_count=excluded.word_count,created_at=excluded.created_at,app_name=excluded.app_name,is_favorite=excluded.is_favorite",params![id,text,string(p,"rawTranscript"),duration/1000.0,text.split_whitespace().count() as i64,created,string(p,"appName"),favorite])?;}
        "dictations"=>{c.execute("INSERT INTO dictations(id,text,raw_transcript,language,duration_ms,corrected,transcription_model,correction_model,created_at,device_id,favorite) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(id) DO UPDATE SET text=excluded.text,raw_transcript=excluded.raw_transcript,language=excluded.language,duration_ms=excluded.duration_ms,corrected=excluded.corrected,transcription_model=excluded.transcription_model,correction_model=excluded.correction_model,created_at=excluded.created_at,device_id=excluded.device_id,favorite=excluded.favorite",params![id,text,string(p,"rawTranscript").unwrap_or(text),string(p,"language").unwrap_or("es"),duration.round() as i64,p.get("corrected").and_then(Value::as_bool).unwrap_or(false) as i64,string(p,"transcriptionModel").unwrap_or("remote"),string(p,"correctionModel"),created,string(p,"deviceId").unwrap_or("remote"),favorite])?;}
        "meetings"=>{
            let synced=if layout==Layout::Windows{"is_synced"}else{"synced"};
            let mut segments=p.get("segments").and_then(Value::as_array).cloned().unwrap_or_default();
            for s in &mut segments {
                let key=if layout==Layout::Windows{"id"}else{"segmentId"};
                let other=if layout==Layout::Windows{"segmentId"}else{"id"};
                if let Some(id)=s.get(other).cloned(){if let Some(obj)=s.as_object_mut(){obj.insert(key.into(),id);}}
            }
            let segments=serde_json::to_string(&segments)?;
            // Never replace a locally stored audio path with a remote payload.
            c.execute(&format!("INSERT INTO meetings(id,title,started_at,ended_at,duration_ms,summary,transcript,participants_json,agreements_json,tasks_json,segments_json,audio_path,audio_asset_id,audio_file_name,audio_sha256,{synced}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16) ON CONFLICT(id) DO UPDATE SET title=excluded.title,started_at=excluded.started_at,ended_at=excluded.ended_at,duration_ms=excluded.duration_ms,summary=excluded.summary,transcript=excluded.transcript,participants_json=excluded.participants_json,agreements_json=excluded.agreements_json,tasks_json=excluded.tasks_json,segments_json=excluded.segments_json,audio_path=COALESCE(excluded.audio_path,meetings.audio_path),audio_asset_id=excluded.audio_asset_id,audio_file_name=excluded.audio_file_name,audio_sha256=excluded.audio_sha256,{synced}=CASE WHEN meetings.audio_path IS NOT NULL AND meetings.{synced}=0 AND excluded.{synced}=1 THEN 0 ELSE excluded.{synced} END"),params![id,string(p,"title").unwrap_or("Reunión"),date(p,"startedAt"),string(p,"endedAt"),number(p,"durationMs").unwrap_or(0.0) as i64,string(p,"summary"),string(p,"transcript"),array(p,"participants"),array(p,"agreements"),array(p,"tasks"),segments,if remote{None}else{string(p,"audioPath")},string(p,"audioAssetId"),string(p,"audioFileName"),string(p,"audioSha256"),remote as i64])?;
        }
        _=>{}
    }
    Ok(())
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn both_layouts_preserve_queue_and_cursor(){
        for layout in [Layout::Windows,Layout::Android]{
            let dir=tempfile::tempdir().unwrap();let path=dir.path().join("flow.db");let mut s=LocalStore::open(&path,layout).unwrap();
            let id=s.write_local("dictations","d","create",&json!({"text":"hola mundo","durationMs":1000})).unwrap();
            assert_eq!(s.stats().unwrap().total_words,2);assert_eq!(s.pending(500).unwrap().len(),1);
            s.set_setting("app_theme","dark").unwrap();s.set_setting("style_work","technical").unwrap();assert_eq!(s.pending(500).unwrap().len(),2);
            assert_eq!(s.acknowledge(&[id]).unwrap(),1);assert_eq!(s.pending(500).unwrap().len(),1);
            let e=SyncEvent{server_seq:4,event_id:"ev".into(),device_id:"other".into(),entity:"dictations".into(),entity_id:"d".into(),operation:"delete".into(),payload:json!({}),created_at:now()};
            assert_eq!(s.apply_events(&[e]).unwrap(),4);assert_eq!(s.stats().unwrap().total_words,0);
            drop(s);let s=LocalStore::open(&path,layout).unwrap();assert_eq!(s.sequence().unwrap(),4);assert_eq!(s.setting("app_theme").unwrap().as_deref(),Some("dark"));
        }
    }
}
