//! PCM16 speech-energy checks ported from AudioCapture.cs. None means unsupported WAV.
fn u16_at(b:&[u8],i:usize)->Option<u16>{Some(u16::from_le_bytes(b.get(i..i+2)?.try_into().ok()?))}
fn u32_at(b:&[u8],i:usize)->Option<u32>{Some(u32::from_le_bytes(b.get(i..i+4)?.try_into().ok()?))}
pub(crate) fn pcm(data:&[u8])->Option<(usize,usize,&[u8])>{
    if data.len()<44 || data.get(..4)?!=b"RIFF" || data.get(8..12)?!=b"WAVE"{return None}
    let mut format=None;
    let mut cursor=12usize;
    while cursor.checked_add(8)?<=data.len(){
        let size=u32_at(data,cursor+4)? as usize;
        let start=cursor+8;
        let end=start.checked_add(size)?;
        match data.get(cursor..cursor+4)?{
            b"fmt "=>{if size<16||end>data.len(){return None} format=Some((u16_at(data,start)?,u16_at(data,start+2)? as usize,u32_at(data,start+4)? as usize,u16_at(data,start+14)?));}
            b"data"=>{let (encoding,channels,rate,bits)=format?;if encoding!=1||channels==0||rate<8000||bits!=16{return None} return Some((channels,rate,data.get(start..end.min(data.len()))?))}
            _=>{}
        }
        cursor=end.checked_add(size&1)?;
    }
    None
}
pub struct SpeechProfile {
    rms:Vec<f64>,
    peaks:Vec<f64>,
    baseline:f64,
}
impl SpeechProfile{
pub fn from_wave(wav:&[u8])->Option<Self>{
    let (channels,rate,data)=pcm(wav)?;
    let frame=channels.checked_mul(2)?;
    let frames_per_window=(rate/50).max(1);
    let bytes_per_window=frame.checked_mul(frames_per_window)?;
    let count=data.len()/bytes_per_window;
    if count<4{return Some(Self{rms:Vec::new(),peaks:Vec::new(),baseline:0.0})}
    let mut rms=Vec::with_capacity(count);
    let mut peaks=Vec::with_capacity(count);
    for window in data.chunks_exact(bytes_per_window){
        let mut sum=0.0f64;let mut peak=0.0f64;
        for samples in window.chunks_exact(frame){
            let max=samples.chunks_exact(2).map(|p|(i16::from_le_bytes([p[0],p[1]]) as f64/32768.0).abs()).fold(0.0f64,f64::max);
            sum+=max*max;peak=peak.max(max);
        }
        rms.push((sum/frames_per_window as f64).sqrt());peaks.push(peak);
    }
    let mut sorted=rms.clone();sorted.sort_by(f64::total_cmp);
    let baseline=sorted[(sorted.len()/10).min(sorted.len()-1)];
    Some(Self{rms,peaks,baseline})
}
pub fn has_speech(&self,range_ms:Option<(i64,i64)>)->bool{
    let count=self.rms.len();
    if count<4{return false}
    let (start,end)=if let Some((s,e))=range_ms.filter(|(s,e)|e>s){
        let start=s.saturating_sub(250).max(0) as usize/20;
        let end=(e.saturating_add(250).max(0) as usize).div_ceil(20);
        (start.min(count-1),end.min(count-1).max(start.min(count-1)))
    }else{(0,count-1)};
    let mut active=0;let mut max_rms=0.0f64;let mut max_peak=0.0f64;
    for i in start..=end{max_rms=max_rms.max(self.rms[i]);max_peak=max_peak.max(self.peaks[i]);if self.rms[i]>=0.0022&&self.peaks[i]>=0.0085{active+=1}}
    active>=3&&!(max_peak<0.022&&max_rms<=0.0022f64.max(self.baseline*1.30))
}
}
pub fn speech_energy(wav:&[u8],range_ms:Option<(i64,i64)>)->Option<bool>{
    SpeechProfile::from_wave(wav).map(|p|p.has_speech(range_ms))
}
#[cfg(test)]
mod tests{
    use super::*;
    fn wave(ms:usize,sample:impl Fn(usize,f64)->i16)->Vec<u8>{
        let count=16*ms;let size=(count*2) as u32;
        let mut out=Vec::new();out.extend(b"RIFF");out.extend((36+size).to_le_bytes());out.extend(b"WAVEfmt ");out.extend(16u32.to_le_bytes());out.extend(1u16.to_le_bytes());out.extend(1u16.to_le_bytes());out.extend(16000u32.to_le_bytes());out.extend(32000u32.to_le_bytes());out.extend(2u16.to_le_bytes());out.extend(16u16.to_le_bytes());out.extend(b"data");out.extend(size.to_le_bytes());
        for i in 0..count{out.extend(sample(i,i as f64/16.0).to_le_bytes())}out
    }
    #[test]fn speech_gate_matches_windows(){
        assert_eq!(speech_energy(&wave(2000,|_,_|0),None),Some(false));
        assert_eq!(speech_energy(&wave(2000,|i,ms|if (500.0..520.0).contains(&ms){((i as f64*0.25).sin()*4500.0)as i16}else{0}),None),Some(false));
        assert_eq!(speech_energy(&wave(2000,|i,_|((i as f64*0.12).sin()*320.0)as i16),None),Some(false));
        let speech=wave(4000,|i,ms|if (300.0..=1100.0).contains(&ms){((i as f64*0.09).sin()*3200.0)as i16}else{0});
        assert_eq!(speech_energy(&speech,None),Some(true));assert_eq!(speech_energy(&speech,Some((300,1100))),Some(true));assert_eq!(speech_energy(&speech,Some((1600,3900))),Some(false));
        assert_eq!(speech_energy(&wave(2500,|i,ms|((i as f64*0.11).sin()*420.0*(0.45+0.55*(ms*std::f64::consts::PI/240.0).sin().abs()))as i16),None),Some(true));
        assert_eq!(speech_energy(b"not wav",None),None);
        let profile=SpeechProfile::from_wave(&speech).unwrap();
        for range in [None,Some((300,1100)),Some((1600,3900)),Some((0,20))]{
            assert_eq!(Some(profile.has_speech(range)),speech_energy(&speech,range));
        }
    }
}
