use super::*;
use rusqlite::Row;
fn parsed_array(s:Option<String>)->Value{
    s.and_then(|x|serde_json::from_str::<Value>(&x).ok()).filter(Value::is_array).unwrap_or_else(||json!([]))
}
fn timestamp(s: String) -> String {
    // Chrono accepts a space separator, but System.Text.Json requires a T.
    if let Ok(date) = DateTime::parse_from_rfc3339(&s) {
        return date.to_rfc3339();
    }
    if let Ok(date) = chrono::NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S%.f") {
        return date.and_utc().to_rfc3339();
    }
    s
}
fn collect<P:rusqlite::Params>(conn:&Connection,sql:&str,params:P,read:impl FnMut(&Row<'_>)->rusqlite::Result<Value>)->Result<Vec<Value>>{
    let mut statement=conn.prepare(sql)?;
    let result=statement.query_map(params,read)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(result)
}
impl LocalStore{
    pub fn pending_records(&self,limit:i64)->Result<Vec<Value>>{
        collect(&self.conn,"SELECT event_id,entity,entity_id,operation,payload_json,created_at FROM sync_outbox ORDER BY created_at,rowid LIMIT ?1",[limit.clamp(1,500)],|r|Ok(json!({
            "eventId":r.get::<_,String>(0)?,"entity":r.get::<_,String>(1)?,"entityId":r.get::<_,String>(2)?,"operation":r.get::<_,String>(3)?,"payloadJson":r.get::<_,String>(4)?,"createdAt":r.get::<_,String>(5)?
        })))
    }
    pub fn history(&self,filter:Option<&str>,category:Option<&str>,limit:i64)->Result<Vec<Value>>{
        let term=filter.filter(|s|!s.trim().is_empty()).map(|s|format!("%{s}%"));
        let limit=limit.clamp(1,10000);
        if self.layout==Layout::Android{
            return collect(&self.conn,"SELECT id,text,raw_transcript,duration_ms,created_at FROM dictations WHERE (?1 IS NULL OR text LIKE ?1 OR raw_transcript LIKE ?1) ORDER BY created_at DESC LIMIT ?2",params![term,limit],|r|Ok(json!({
                "id":r.get::<_,String>(0)?,"text":r.get::<_,String>(1)?,"rawTranscript":r.get::<_,String>(2)?,"durationMs":r.get::<_,i64>(3)?,"createdAt":r.get::<_,i64>(4)?
            })))
        }
        let sql=format!("SELECT id,text,raw_transcript,COALESCE(duration_seconds,0),COALESCE(word_count,0),created_at,app_name,COALESCE(is_favorite,0) FROM dictations_history WHERE (?1 IS NULL OR text LIKE ?1 OR raw_transcript LIKE ?1 OR app_name LIKE ?1) {} ORDER BY created_at DESC LIMIT ?2",match category{Some("favorites")=>"AND is_favorite=1",Some("today")=>"AND date(created_at,'localtime')=date('now','localtime')",_=>""});
        collect(&self.conn,&sql,params![term,limit],|r|Ok(json!({"id":r.get::<_,String>(0)?,"text":r.get::<_,String>(1)?,"rawTranscript":r.get::<_,Option<String>>(2)?,"durationSeconds":r.get::<_,f64>(3)?,"wordCount":r.get::<_,i64>(4)?,"createdAt":timestamp(r.get::<_,String>(5)?),"appName":r.get::<_,Option<String>>(6)?,"isFavorite":r.get::<_,i64>(7)?==1})))
    }
    pub fn vocabulary(&self,snippets:bool,filter:Option<&str>)->Result<Vec<Value>>{
        let (table,word,replacement,first,second)=if snippets{("snippets","trigger","expansion","trigger","expansion")}else{("dictionary_entries","word","replacement","word","replacement")};
        let term=filter.filter(|x|!x.trim().is_empty()).map(|s|format!("%{s}%"));
        let sql=format!("SELECT id,{word},{replacement},category,CAST(created_at AS TEXT) FROM {table} WHERE (?1 IS NULL OR {word} LIKE ?1 OR {replacement} LIKE ?1 OR category LIKE ?1) ORDER BY {word} ASC");
        collect(&self.conn,&sql,[term],|r|{
            let mut item=json!({"id":r.get::<_,String>(0)?,"category":r.get::<_,Option<String>>(3)?,"createdAt":timestamp(r.get::<_,String>(4)?)});
            item[first]=json!(r.get::<_,String>(1)?);
            item[second]=json!(r.get::<_,Option<String>>(2)?);
            Ok(item)
        })
    }
    pub fn meeting_records(&self,limit:i64,unsynced:bool)->Result<Vec<Value>>{
        let synced=if self.layout==Layout::Windows{"is_synced"}else{"synced"};
        let sql=format!("SELECT id,title,started_at,ended_at,duration_ms,summary,transcript,participants_json,agreements_json,tasks_json,segments_json,audio_path,audio_asset_id,audio_file_name,audio_sha256,{synced} FROM meetings {} ORDER BY started_at {} LIMIT ?1",if unsynced{format!("WHERE {synced}=0")}else{String::new()},if unsynced{"ASC"}else{"DESC"});
        collect(&self.conn,&sql,[limit.clamp(1,10000)],|r|{
            let mut segments=parsed_array(r.get(10)?);
            if let Some(items)=segments.as_array_mut(){for item in items{if item.get("id").is_none(){if let Some(id)=item.get("segmentId").cloned(){item["id"]=id;}}}}
            Ok(json!({"id":r.get::<_,String>(0)?,"title":r.get::<_,String>(1)?,"startedAt":timestamp(r.get::<_,String>(2)?),"endedAt":r.get::<_,Option<String>>(3)?.map(timestamp),"durationMs":r.get::<_,Option<i64>>(4)?.unwrap_or(0),"summary":r.get::<_,Option<String>>(5)?,"transcript":r.get::<_,Option<String>>(6)?,"participants":parsed_array(r.get(7)?),"agreements":parsed_array(r.get(8)?),"tasks":parsed_array(r.get(9)?),"segments":segments,"audioPath":r.get::<_,Option<String>>(11)?,"audioAssetId":r.get::<_,Option<String>>(12)?,"audioFileName":r.get::<_,Option<String>>(13)?,"audioSha256":r.get::<_,Option<String>>(14)?,"isSynced":r.get::<_,Option<i64>>(15)?.unwrap_or(0)==1}))
        })
    }
    pub fn enqueue_with_id(&self,entity:&str,id:&str,mutation:&str,payload:&Value,event_id:Option<&str>)->Result<String>{
        if !safe_payload(entity,id,payload){bail!("invalid entity")}
        let event=event_id.filter(|s|!s.is_empty()).map(str::to_owned).unwrap_or_else(||Uuid::new_v4().to_string());
        // Deterministic snapshot IDs may be retried after an interrupted snapshot.
        let existing:Option<String>=self.conn.query_row("SELECT event_id FROM sync_outbox WHERE event_id=?1",[&event],|r|r.get(0)).optional()?;
        if existing.is_none(){enqueue(&self.conn,self.layout,&event,entity,id,mutation,payload)?;}
        Ok(event)
    }
    pub fn set_sequence(&self,seq:i64)->Result<()>{
        self.conn.execute("INSERT INTO sync_state(key,value) VALUES ('server_seq',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[seq.max(0).to_string()])?;Ok(())
    }
    pub fn mark_meeting(&self,id:&str,synced:bool)->Result<()>{
        let column=if self.layout==Layout::Windows{"is_synced"}else{"synced"};
        self.conn.execute(&format!("UPDATE meetings SET {column}=?1 WHERE id=?2"),params![synced as i64,id])?;Ok(())
    }
    pub fn save_and_enqueue_meeting(&mut self,id:&str,payload:&Value)->Result<String>{
        let mut wire=payload.clone();
        let obj=wire.as_object_mut().ok_or_else(||anyhow::anyhow!("invalid meeting payload"))?;
        obj.insert("meetingId".into(),json!(id));
        obj.insert("exportToKnowledge".into(),json!(true));
        obj.remove("id");obj.remove("isSynced");
        if let Some(items)=obj.get_mut("segments").and_then(Value::as_array_mut){
            for item in items{
                if item.get("segmentId").is_none(){if let Some(id)=item.get("id").cloned(){item["segmentId"]=id;}}
                if let Some(o)=item.as_object_mut(){o.remove("id");}
            }
        }
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        apply(&tx,self.layout,"meetings",id,"upsert",&wire,false)?;
        let eid=Uuid::new_v4().to_string();
        enqueue(&tx,self.layout,&eid,"meetings",id,"upsert",&wire)?;
        tx.commit()?;Ok(eid)
    }
    pub fn save_meeting(&mut self,id:&str,payload:&Value,synced:bool)->Result<()>{
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        apply(&tx,self.layout,"meetings",id,"upsert",payload,false)?;
        let column=if self.layout==Layout::Windows{"is_synced"}else{"synced"};
        tx.execute(&format!("UPDATE meetings SET {column}=?1 WHERE id=?2"),params![synced as i64,id])?;
        tx.commit()?;Ok(())
    }
    pub fn toggle_favorite(&mut self,id:&str)->Result<()>{
        if self.layout!=Layout::Windows{bail!("unsupported layout")}
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE dictations_history SET is_favorite=CASE WHEN is_favorite=1 THEN 0 ELSE 1 END WHERE id=?1",[id])?>0{
            let payload=tx.query_row("SELECT text,raw_transcript,duration_seconds,created_at,app_name,is_favorite FROM dictations_history WHERE id=?1",[id],|r|Ok(json!({"dictationId":id,"text":r.get::<_,String>(0)?,"rawTranscript":r.get::<_,Option<String>>(1)?,"durationSeconds":r.get::<_,Option<f64>>(2)?.unwrap_or(0.0),"createdAt":r.get::<_,String>(3)?,"appName":r.get::<_,Option<String>>(4)?,"favorite":r.get::<_,i64>(5)?==1})))?;
            enqueue(&tx,self.layout,&Uuid::new_v4().to_string(),"dictations",id,"upsert",&payload)?;
        }
        tx.commit()?;Ok(())
    }
    pub fn clear_history(&mut self)->Result<()>{
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let table=if self.layout==Layout::Windows{"dictations_history"}else{"dictations"};
        let ids={let mut s=tx.prepare(&format!("SELECT id FROM {table}"))?;let ids=s.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;ids};
        tx.execute(&format!("DELETE FROM {table}"),[])?;
        for id in ids{enqueue(&tx,self.layout,&Uuid::new_v4().to_string(),"dictations",&id,"delete",&json!({"id":id}))?;}
        tx.commit()?;Ok(())
    }
    pub fn settings(&self)->Result<Vec<Value>>{
        let rows=collect(&self.conn,"SELECT key,value FROM app_settings ORDER BY key",[],|r|Ok(json!({"key":r.get::<_,String>(0)?,"value":r.get::<_,String>(1)?})))?;
        Ok(rows.into_iter().filter(|v|v["key"].as_str().is_some_and(syncable_setting)).collect())
    }
    pub fn set_settings(&mut self,values:&Value,sync:bool)->Result<()>{
        let items=values.as_array().ok_or_else(||anyhow::anyhow!("expected settings array"))?;
        let tx=self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for item in items{
            let key=string(item,"key").ok_or_else(||anyhow::anyhow!("missing key"))?;
            let value=item.get("value").and_then(Value::as_str).ok_or_else(||anyhow::anyhow!("missing value"))?;
            if sync&&!syncable_setting(key){bail!("non-syncable setting")}
            tx.execute("INSERT INTO app_settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",params![key,value])?;
            if sync{enqueue(&tx,self.layout,&Uuid::new_v4().to_string(),"settings",key,"upsert",&json!({"id":key,"key":key,"value":value}))?;}
        }
        tx.commit()?;Ok(())
    }
    pub fn remove_setting(&self,key:&str)->Result<()>{self.conn.execute("DELETE FROM app_settings WHERE key=?1",[key])?;Ok(())}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn history_vocabulary_and_atomic_favorite(){
        let dir=tempfile::tempdir().unwrap();
        let mut s=LocalStore::open(&dir.path().join("flow.db"),Layout::Windows).unwrap();
        s.write_local("dictations","d","create",&json!({"text":"hola mundo","durationMs":1000})).unwrap();
        s.toggle_favorite("d").unwrap();
        assert_eq!(s.history(None,Some("favorites"),100).unwrap()[0]["isFavorite"],true);
        s.write_local("dictionary","v","upsert",&json!({"word":"Flow"})).unwrap();
        assert_eq!(s.vocabulary(false,Some("Flow")).unwrap()[0]["word"],"Flow");
        s.set_settings(&json!([{"key":"style_work","value":"formal"}]),true).unwrap();
        assert_eq!(s.settings().unwrap()[0]["value"],"formal");
        s.clear_history().unwrap();
        assert!(s.history(None,None,100).unwrap().is_empty());
        assert_eq!(s.pending_records(100).unwrap().last().unwrap()["operation"],"delete");
    }
}
