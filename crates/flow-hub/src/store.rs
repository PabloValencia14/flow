use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Utc};
use flow_core::protocol::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::{Path, PathBuf}, time::Duration};
use uuid::Uuid;

pub struct Store { pub database: PathBuf, pub knowledge: PathBuf }
fn now() -> String { Utc::now().to_rfc3339() }
fn id() -> String { Uuid::now_v7().to_string() }
fn nonempty(value: Option<&str>) -> Option<&str> { value.filter(|x| !x.trim().is_empty()) }
const MEETING_SELECT: &str = "SELECT meeting_id,title,started_at,summary,knowledge_path,text_path,ended_at,duration_ms,audio_asset_id FROM meetings";
fn meeting_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MeetingView> {
    Ok(MeetingView {meeting_id:r.get(0)?,title:r.get(1)?,started_at:r.get(2)?,summary:r.get(3)?,knowledge_path:r.get(4)?,text_path:r.get(5)?,ended_at:r.get(6)?,duration_ms:r.get(7)?,audio_asset_id:r.get(8)?})
}
fn event_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SyncEvent> {
    let raw: String = r.get(6)?;
    let payload = serde_json::from_str(&raw).map_err(|e| rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(e)))?;
    Ok(SyncEvent {server_seq:r.get(0)?,event_id:r.get(1)?,device_id:r.get(2)?,entity:r.get(3)?,entity_id:r.get(4)?,operation:r.get(5)?,payload,created_at:r.get(7)?})
}
fn insert_event(tx: &Transaction<'_>, event_id: &str, device_id: &str, entity: &str, entity_id: &str, operation: &str, payload: Value) -> Result<Option<SyncEvent>> {
    let created_at = now();
    if tx.execute("INSERT OR IGNORE INTO sync_events(event_id,device_id,entity,entity_id,operation,payload_json,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7)", params![event_id,device_id,entity,entity_id,operation,payload.to_string(),created_at])? == 0 {return Ok(None)}
    Ok(Some(SyncEvent {server_seq:tx.last_insert_rowid(),event_id:event_id.into(),device_id:device_id.into(),entity:entity.into(),entity_id:entity_id.into(),operation:operation.into(),payload,created_at}))
}
impl Store {
    fn open(&self) -> Result<Connection> {
        let c = Connection::open(&self.database)?;
        c.busy_timeout(Duration::from_secs(10))?;
        c.execute_batch("PRAGMA foreign_keys=ON;")?;
        Ok(c)
    }
    pub fn init(&self) -> Result<()> {
        if let Some(parent) = self.database.parent().filter(|p| !p.as_os_str().is_empty()) { fs::create_dir_all(parent)?; }
        fs::create_dir_all(&self.knowledge)?;
        let c = self.open()?;
        c.execute_batch(include_str!("schema.sql"))?;
        let mut stmt = c.prepare("PRAGMA table_info(meetings)")?;
        let columns = stmt.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for (name, ty) in [("ended_at","TEXT"),("duration_ms","INTEGER NOT NULL DEFAULT 0"),("text_path","TEXT"),("audio_asset_id","TEXT"),("audio_file_name","TEXT"),("audio_sha256","TEXT")] {
            if !columns.iter().any(|x| x == name) { c.execute_batch(&format!("ALTER TABLE meetings ADD COLUMN {name} {ty}"))?; }
        }
        Ok(())
    }
    pub fn health(&self) -> Result<()> { self.open()?.prepare("SELECT 1 FROM sync_events LIMIT 1")?.exists([])?; Ok(()) }
    pub fn devices(&self) -> Result<Vec<DeviceView>> {
        let c = self.open()?;
        let mut s = c.prepare("SELECT device_id,name,platform,version,last_seen,last_server_seq FROM devices ORDER BY name")?;
        let rows = s.query_map([], |r| Ok(DeviceView {device_id:r.get(0)?,name:r.get(1)?,platform:r.get(2)?,version:r.get(3)?,last_seen:r.get(4)?,last_server_seq:r.get(5)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn device(&self, req: DeviceRequest) -> Result<(DeviceView, Option<SyncEvent>)> {
        let mut c = self.open()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<(String,String,Option<String>,i64)> = tx.query_row("SELECT name,platform,version,last_server_seq FROM devices WHERE device_id=?1", [&req.device_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        let changed = existing.as_ref().map_or(true, |(n,p,v,_)| n != &req.name || p != &req.platform || v != &req.version);
        let seen = now();
        tx.execute("INSERT INTO devices(device_id,name,platform,version,last_seen) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(device_id) DO UPDATE SET name=excluded.name,platform=excluded.platform,version=excluded.version,last_seen=excluded.last_seen", params![req.device_id,req.name,req.platform,req.version,seen])?;
        let event = if changed { insert_event(&tx,&id(),&req.device_id,"devices",&req.device_id,"upsert",serde_json::to_value(&req)?)? } else {None};
        let seq = event.as_ref().map(|x|x.server_seq).or_else(||existing.map(|x|x.3)).unwrap_or(0);
        if changed { tx.execute("UPDATE devices SET last_server_seq=?1 WHERE device_id=?2", params![seq,req.device_id])?; }
        tx.commit()?;
        Ok((DeviceView {device_id:req.device_id,name:req.name,platform:req.platform,version:req.version,last_seen:seen,last_server_seq:seq},event))
    }
    pub fn pull(&self, after: i64, limit: i64) -> Result<Vec<SyncEvent>> {
        let c = self.open()?;
        let mut s = c.prepare("SELECT server_seq,event_id,device_id,entity,entity_id,operation,payload_json,created_at FROM sync_events WHERE server_seq>?1 ORDER BY server_seq LIMIT ?2")?;
        let rows = s.query_map(params![after.max(0),limit.clamp(1,2000)], event_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn push(&self, req: SyncPushRequest) -> Result<SyncPushResponse> {
        let mut c = self.open()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut events = Vec::new();
        let mut ack = Vec::new();
        for op in req.operations {
            if [op.entity.as_str(),op.entity_id.as_str(),op.operation.as_str()].iter().any(|s|s.trim().is_empty()) {bail!("invalid sync operation")}
            let supplied = nonempty(op.event_id.as_deref());
            let eid = supplied.map(str::to_owned).unwrap_or_else(id);
            if let Some(eid) = supplied { if !ack.iter().any(|x|x==eid) { ack.push(eid.to_owned()); } }
            if let Some(event) = insert_event(&tx,&eid,&req.device_id,&op.entity,&op.entity_id,&op.operation,op.payload)? {
                if op.entity.eq_ignore_ascii_case("meetings") {
                    if op.operation.eq_ignore_ascii_case("delete") {
                        tx.execute("DELETE FROM audio_assets WHERE meeting_id=?1", [&op.entity_id])?;
                        tx.execute("DELETE FROM meeting_segments WHERE meeting_id=?1", [&op.entity_id])?;
                        tx.execute("DELETE FROM meetings WHERE meeting_id=?1", [&op.entity_id])?;
                    } else if op.operation.eq_ignore_ascii_case("create") || op.operation.eq_ignore_ascii_case("upsert") {
                        let p: MeetingSyncPayload = serde_json::from_value(event.payload.clone())?;
                        let mid = nonempty(p.meeting_id.as_deref()).unwrap_or(&op.entity_id).to_owned();
                        let meeting = MeetingRequest {title:p.title.unwrap_or_else(||"Reunión".into()),started_at:p.started_at,participants:p.participants,summary:p.summary,agreements:p.agreements,tasks:p.tasks,transcript:p.transcript,export_to_knowledge:p.export_to_knowledge,meeting_id:Some(mid.clone()),ended_at:p.ended_at,duration_ms:p.duration_ms,segments:p.segments,audio_asset_id:p.audio_asset_id,audio_file_name:p.audio_file_name,audio_sha256:p.audio_sha256};
                        self.write_meeting(&tx,&mid,&meeting)?;
                    }
                }
                events.push(event);
            }
        }
        tx.commit()?;
        Ok(SyncPushResponse {accepted:events.len(),acknowledged_event_ids:ack,server_seq:events.last().map(|e|e.server_seq),events})
    }
    fn write_meeting(&self, tx: &Transaction<'_>, mid: &str, req: &MeetingRequest) -> Result<MeetingView> {
        let date = req.started_at.as_deref().map(DateTime::parse_from_rfc3339).transpose()?.unwrap_or_else(||Utc::now().fixed_offset());
        let started = date.to_rfc3339();
        let (md, txt) = if req.export_to_knowledge { let (m,t)=export(&self.knowledge,mid,req,date)?; (Some(m),Some(t)) } else {(None,None)};
        tx.execute("INSERT INTO meetings(meeting_id,title,started_at,summary,knowledge_path,ended_at,duration_ms,text_path,audio_asset_id,audio_file_name,audio_sha256) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(meeting_id) DO UPDATE SET title=excluded.title,started_at=excluded.started_at,summary=excluded.summary,knowledge_path=excluded.knowledge_path,ended_at=excluded.ended_at,duration_ms=excluded.duration_ms,text_path=excluded.text_path,audio_asset_id=excluded.audio_asset_id,audio_file_name=excluded.audio_file_name,audio_sha256=excluded.audio_sha256", params![mid,req.title,started,req.summary,md,req.ended_at,req.duration_ms,txt,req.audio_asset_id,req.audio_file_name,req.audio_sha256])?;
        tx.execute("DELETE FROM meeting_segments WHERE meeting_id=?1",[mid])?;
        for segment in req.segments.iter().flatten() {
            tx.execute("INSERT INTO meeting_segments(segment_id,meeting_id,payload_json) VALUES (?1,?2,?3)", params![segment.segment_id,mid,serde_json::to_string(segment)?])?;
        }
        Ok(MeetingView {meeting_id:mid.into(),title:req.title.clone(),started_at:started,summary:req.summary.clone(),knowledge_path:md,text_path:txt,ended_at:req.ended_at.clone(),duration_ms:req.duration_ms,audio_asset_id:req.audio_asset_id.clone()})
    }
    pub fn create_meeting(&self, req: MeetingRequest) -> Result<(MeetingView,Option<SyncEvent>)> {
        let mid = nonempty(req.meeting_id.as_deref()).map(|x|x.trim().to_owned()).unwrap_or_else(id);
        let mut c = self.open()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = tx.query_row(&format!("{MEETING_SELECT} WHERE meeting_id=?1"), [&mid], meeting_row).optional()?;
        if let Some(existing)=existing { return Ok((existing,None)); }
        let view = self.write_meeting(&tx,&mid,&req)?;
        let mut payload = serde_json::to_value(req)?;
        payload["meetingId"]=json!(mid); payload["startedAt"]=json!(view.started_at); payload["knowledgePath"]=json!(view.knowledge_path); payload["textPath"]=json!(view.text_path);
        let event = insert_event(&tx,&format!("meeting:{mid}"),"flowhub","meetings",&mid,"create",payload)?.ok_or_else(||anyhow!("duplicate meeting event"))?;
        tx.commit()?;
        Ok((view,Some(event)))
    }
    pub fn meetings(&self) -> Result<Vec<MeetingView>> {
        let c=self.open()?;
        let mut s=c.prepare(&format!("{MEETING_SELECT} ORDER BY started_at DESC"))?;
        let rows=s.query_map([],meeting_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn audio_root(&self)->PathBuf{self.database.parent().unwrap_or(Path::new(".")).join("audio-assets")}
    #[cfg(test)]
    pub fn save_audio(&self,mid:&str,filename:&str,expected:&str,data:&[u8])->Result<Option<AudioAssetView>>{
        use std::io::Write;
        let hash=format!("{:x}",Sha256::digest(data));
        if !expected.trim().is_empty()&&!hash.eq_ignore_ascii_case(expected.trim()){bail!("sha256 mismatch")}
        fs::create_dir_all(self.audio_root())?;
        let mut tmp=tempfile::NamedTempFile::new_in(self.audio_root())?;
        tmp.write_all(data)?;tmp.as_file().sync_all()?;
        self.publish_audio(mid,filename,hash,data.len() as u64,tmp)
    }
    pub fn publish_audio(&self,mid:&str,filename:&str,hash:String,length:u64,temp:tempfile::NamedTempFile)->Result<Option<AudioAssetView>>{
        let mut c=self.open()?;
        let tx=c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT 1 FROM meetings WHERE meeting_id=?1",[mid],|r|r.get::<_,i64>(0)).optional()?.is_none(){return Ok(None)}
        let ext=Path::new(filename).extension().and_then(|x|x.to_str()).filter(|x|!x.is_empty()&&x.len()<=7&&x.chars().all(|c|c.is_ascii_alphanumeric())).unwrap_or("audio").to_ascii_lowercase();
        let path=self.audio_root().join(format!("{}-{}.{}",format!("{:x}",Sha256::digest(mid.as_bytes())),hash,ext));
        let created=if path.exists(){false}else{temp.persist_noclobber(&path).map_err(|e|e.error)?;true};
        let path_text=path.to_string_lossy().into_owned();
        let name=path.file_name().unwrap().to_string_lossy();
        let result=(||->Result<()>{
            tx.execute("INSERT INTO audio_assets(asset_id,meeting_id,path,sha256) VALUES (?1,?1,?2,?3) ON CONFLICT(asset_id) DO UPDATE SET path=excluded.path,sha256=excluded.sha256",params![mid,path_text,hash])?;
            tx.execute("UPDATE meetings SET audio_asset_id=?1,audio_file_name=?2,audio_sha256=?3 WHERE meeting_id=?1",params![mid,name,hash])?;
            tx.commit()?;Ok(())
        })();
        if let Err(e)=result{if created{let _=fs::remove_file(&path);}return Err(e)}
        Ok(Some(AudioAssetView{asset_id:mid.into(),path:path_text,content_type:"application/octet-stream".into(),sha256:hash,length:length as i64}))
    }
    pub fn audio_path(&self,mid:&str)->Result<Option<PathBuf>> {
        let p:Option<String>=self.open()?.query_row("SELECT path FROM audio_assets WHERE meeting_id=?1 ORDER BY asset_id LIMIT 1",[mid],|r|r.get(0)).optional()?;
        Ok(p.map(PathBuf::from).filter(|p|p.is_file()))
    }
}
fn slug(s:&str)->String {
    let out:String=s.to_lowercase().chars().take(100).map(|c|if c.is_alphanumeric(){c}else{'-'}).collect();
    let out=out.trim_matches('-');
    if out.is_empty(){"reunion".into()}else{out.into()}
}
fn stamp(ms:i64)->String {let s=ms.max(0)/1000;format!("{:02}:{:02}",s/60,s%60)}
fn export(root:&Path, mid:&str, req:&MeetingRequest,date:DateTime<chrono::FixedOffset>)->Result<(String,String)> {
    let folder=root.join("Vault").join("Meetings").join(date.format("%Y").to_string()).join(date.format("%m").to_string());
    fs::create_dir_all(&folder)?;
    let safe_id=slug(&mid.chars().take(8).collect::<String>());
    let md=folder.join(format!("{} - {} - {}.md",date.format("%Y-%m-%d"),slug(&req.title),safe_id));
    let txt=md.with_extension("txt");
    let participants=req.participants.as_ref().filter(|x|!x.is_empty()).map(|x|x.join(", ")).unwrap_or_else(||"—".into());
    let list=|values:&Option<Vec<String>>,prefix:&str|values.as_ref().filter(|x|!x.is_empty()).map(|x|x.iter().map(|s|format!("{prefix}{s}")).collect::<Vec<_>>().join("\n")).unwrap_or_else(||format!("{prefix}—"));
    let mut segments=req.segments.clone().unwrap_or_default();
    segments.sort_by_key(|s|s.start_ms);
    let (transcript,plain)=if segments.is_empty(){(req.transcript.clone().unwrap_or_else(||"—".into()),req.transcript.clone().unwrap_or_default())}else{
        (segments.iter().map(|s|format!("- **[{}] {}:** {}",stamp(s.start_ms),s.speaker,s.text)).collect::<Vec<_>>().join("\n"),segments.iter().map(|s|format!("[{}] {}: {}",stamp(s.start_ms),s.speaker,s.text)).collect::<Vec<_>>().join("\n\n"))
    };
    fs::write(&md,format!("# {}\n\nFecha: {} UTC\nFlow meeting ID: \x60{}\x60\n\n## Participantes\n\n{}\n\n## Resumen\n\n{}\n\n## Acuerdos\n\n{}\n\n## Tareas\n\n{}\n\n## Transcripción\n\n{}\n",req.title,date.format("%d/%m/%Y %H:%M"),mid,participants,req.summary.as_deref().unwrap_or("—"),list(&req.agreements,"- "),list(&req.tasks,"- [ ] "),transcript))?;
    fs::write(&txt,plain)?;
    Ok((md.strip_prefix(root)?.to_string_lossy().into_owned(),txt.strip_prefix(root)?.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idempotency_and_meeting_roundtrip(){
        let dir=tempfile::tempdir().unwrap();
        let s=Store{database:dir.path().join("flow.db"),knowledge:dir.path().join("knowledge")};
        s.init().unwrap();s.init().unwrap();
        let r:SyncPushRequest=serde_json::from_value(json!({"deviceId":"test","operations":[{"eventId":"ev1","entity":"dictations","entityId":"d1","operation":"create","payload":{"text":"hola"}}]})).unwrap();
        let first=s.push(r.clone()).unwrap();
        let retry=s.push(r).unwrap();
        assert_eq!(first.accepted,1);assert_eq!(retry.accepted,0);assert_eq!(retry.acknowledged_event_ids,vec!["ev1".to_owned()]);
        assert_eq!(s.pull(0,500).unwrap().len(),1);
        let d=DeviceRequest{device_id:"dev".into(),name:"Windows".into(),platform:"windows".into(),version:None};
        assert!(s.device(d.clone()).unwrap().1.is_some());assert!(s.device(d).unwrap().1.is_none());
        let m:MeetingRequest=serde_json::from_value(json!({"title":"Reunión","meetingId":"meeting1","transcript":"Hola","segments":[{"segmentId":"s1","speaker":"Persona 1","startMs":1000,"endMs":2000,"text":"Hola"}]})).unwrap();
        let (view,event)=s.create_meeting(m.clone()).unwrap();
        assert!(event.is_some());assert!(s.create_meeting(m).unwrap().1.is_none());assert_eq!(s.meetings().unwrap().len(),1);
        assert!(dir.path().join("knowledge").join(view.knowledge_path.unwrap()).is_file());
        assert!(s.save_audio("meeting1","a.wav","bad",b"audio").is_err());
        let asset=s.save_audio("meeting1","a.wav","",b"audio").unwrap().unwrap();
        assert_eq!(asset.length,5);assert_eq!(fs::read(s.audio_path("meeting1").unwrap().unwrap()).unwrap(),b"audio");
        let delete:SyncPushRequest=serde_json::from_value(json!({"deviceId":"test","operations":[{"eventId":"ev2","entity":"meetings","entityId":"meeting1","operation":"delete","payload":{}}]})).unwrap();
        s.push(delete).unwrap();assert!(s.meetings().unwrap().is_empty());assert!(s.audio_path("meeting1").unwrap().is_none());
    }
}
