//! REST client; retries are driven by the host. Acknowledgements and pull cursors remain independent.
use crate::LocalStore;
use anyhow::{bail,Context,Result};
use flow_core::protocol::*;
use reqwest::{Client,RequestBuilder,Url};
use std::{net::Ipv4Addr,time::Duration,path::Path};
use serde::Serialize;

pub struct HubClient{http:Client,base:Url,token:Option<String>}
impl HubClient{
    pub fn new(base:&str,token:Option<String>)->Result<Self>{
        let mut base=Url::parse(base.trim())?;
        if !base.username().is_empty()||base.password().is_some()||base.query().is_some()||base.fragment().is_some(){bail!("FlowHub URL must not contain credentials, a query or a fragment")}
        match base.scheme(){
            "https"=>{},
            "http"=>{
                let host=base.host_str().unwrap_or("");
                let tailnet=host.parse::<Ipv4Addr>().map(|ip|{let a=ip.octets();a[0]==100&&(64..=127).contains(&a[1])}).unwrap_or(false);
                if host!="localhost"&&host!="127.0.0.1"&&host!="[::1]"&&!tailnet{bail!("plain HTTP is restricted to loopback or Tailscale addresses")}
            }
            _=>bail!("unsupported URL scheme")
        }
        if !base.path().ends_with('/') {
            base.path_segments_mut().map_err(|_|anyhow::anyhow!("invalid base URL"))?.push("");
        }
        let http=Client::builder().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(120)).build()?;
        Ok(Self{http,base,token:token.filter(|x|!x.trim().is_empty())})
    }
    fn request(&self,method:reqwest::Method,path:&str)->Result<RequestBuilder>{
        let req=self.http.request(method,self.base.join(path)?);
        Ok(if let Some(token)=&self.token{req.bearer_auth(token)}else{req})
    }
    pub async fn check(&self)->Result<bool>{
        self.request(reqwest::Method::GET,"v1/devices")?.send().await?.error_for_status()?;
        Ok(true)
    }
    pub async fn create_meeting(&self,req:&MeetingRequest)->Result<MeetingView>{
        Ok(self.request(reqwest::Method::POST,"v1/meetings")?.json(req).send().await?.error_for_status()?.json().await?)
    }
    pub async fn register(&self,device:&DeviceRequest)->Result<DeviceView>{
        Ok(self.request(reqwest::Method::POST,"v1/devices")?.json(device).send().await?.error_for_status()?.json().await?)
    }
    pub async fn push(&self,req:&SyncPushRequest)->Result<SyncPushResponse>{
        Ok(self.request(reqwest::Method::POST,"v1/sync/push")?.json(req).send().await?.error_for_status()?.json().await?)
    }
    pub async fn pull(&self,after:i64,limit:i64)->Result<Vec<SyncEvent>>{
        Ok(self.request(reqwest::Method::GET,"v1/sync/pull")?.query(&[("after",after.max(0)),("limit",limit.clamp(1,2000))]).send().await?.error_for_status()?.json().await?)
    }
    fn audio_url(&self,mid:&str)->Result<Url>{
        let mut url=self.base.clone();url.path_segments_mut().map_err(|_|anyhow::anyhow!("invalid base URL"))?.pop_if_empty().extend(["v1","meetings",mid,"audio"]);Ok(url)
    }
    pub async fn upload_audio(&self,mid:&str,file:&Path,filename:Option<&str>,sha256:Option<&str>)->Result<AudioAssetView>{
        let url=self.audio_url(mid)?;
        let name=filename.filter(|s|!s.trim().is_empty()).or_else(||file.file_name().and_then(|s|s.to_str())).context("invalid audio filename")?;
        let data=tokio::fs::File::open(file).await?;
        let length=data.metadata().await?.len();
        if length==0{bail!("empty audio file")}
        let stream=tokio_util::io::ReaderStream::new(data);
        let req=self.http.post(url).query(&[("filename",name)]).header("Content-Type","application/octet-stream").header("Content-Length",length);
        let req=if let Some(token)=&self.token{req.bearer_auth(token)}else{req};
        let req=if let Some(hash)=sha256{req.header("X-Flow-SHA256",hash)}else{req};
        Ok(req.body(reqwest::Body::wrap_stream(stream)).send().await?.error_for_status()?.json().await?)
    }
    // A maximum of 20 pages bounds one synchronization pass. Any unacknowledged
    // local events remain durable; push serverSeq never advances the pull cursor.
    pub async fn sync_once(&self,store:&mut LocalStore,device:&DeviceRequest)->Result<SyncSummary>{
        self.register(device).await?;
        let pending=store.pending(100)?;
        let mut uploaded=0;
        if !pending.is_empty(){
            let ids:std::collections::HashSet<String>=pending.iter().filter_map(|o|o.event_id.clone()).collect();
            let reply=self.push(&SyncPushRequest{device_id:device.device_id.clone(),operations:pending}).await?;
            let ack=reply.acknowledged_event_ids.into_iter().filter(|id|ids.contains(id)).collect::<Vec<_>>();
            uploaded=store.acknowledge(&ack)?;
        }
        let mut pulled=0;
        for _ in 0..20{
            let after=store.sequence()?;
            let page=self.pull(after,500).await?;
            if page.is_empty(){break}
            if page[0].server_seq<=after||page.windows(2).any(|w|w[0].server_seq>=w[1].server_seq){bail!("unordered server events")}
            store.apply_events(&page)?;
            pulled+=page.len();
            if page.len()<500{break}
        }
        Ok(SyncSummary{uploaded,pulled,server_seq:store.sequence()?})
    }
}
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct SyncSummary{pub uploaded:usize,pub pulled:usize,pub server_seq:i64}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn rejects_insecure_and_ambiguous_endpoints(){
        assert!(HubClient::new("http://192.168.1.1:8790",None).is_err());
        assert!(HubClient::new("http://100.64.0.10:8790",None).is_ok());
        assert!(HubClient::new("https://example.com/flow?key=test",None).is_err());
        assert!(HubClient::new("https://user:pass@example.com",None).is_err());
        assert!(HubClient::new("http://127.0.0.1:8790",None).is_ok());
    }

    #[test]
    fn preserves_the_reverse_proxy_path_for_api_and_audio() {
        let hub = HubClient::new("https://example.com/services/flow", None).unwrap();
        let request = hub.request(reqwest::Method::GET, "v1/devices").unwrap().build().unwrap();
        assert_eq!(request.url().as_str(), "https://example.com/services/flow/v1/devices");
        assert_eq!(hub.audio_url("a/b").unwrap().as_str(), "https://example.com/services/flow/v1/meetings/a%2Fb/audio");
    }
}
