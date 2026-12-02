//! Streaming PCM16 WAV sink. Completed files are published only after the
//! header and audio are flushed. A failed/interrupted recording leaves a
//! .partial file for recovery rather than silently deleting captured samples.
use std::{fs::{self,File,OpenOptions},io::{self,BufWriter,Seek,SeekFrom,Write},path::{Path,PathBuf}};

const MAX_DATA:u64=u32::MAX as u64-36;
pub fn header(rate:u32,channels:u16,data_len:u32)->io::Result<[u8;44]>{
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"invalid PCM16 WAV format or length");
    let align=channels.checked_mul(2).filter(|v|*v>0).ok_or_else(invalid)?;
    let byte_rate=rate.checked_mul(u32::from(align)).filter(|v|*v>0).ok_or_else(invalid)?;
    let riff=data_len.checked_add(36).ok_or_else(invalid)?;
    if data_len%u32::from(align)!=0{return Err(invalid())}
    let mut h=[0;44];
    h[0..4].copy_from_slice(b"RIFF");h[4..8].copy_from_slice(&riff.to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());h[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    h[32..34].copy_from_slice(&align.to_le_bytes());h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");h[40..44].copy_from_slice(&data_len.to_le_bytes());
    Ok(h)
}
pub struct WaveSink{
    writer:BufWriter<File>,partial:PathBuf,destination:PathBuf,rate:u32,channels:u16,len:u64
}
impl WaveSink{
    pub fn create(destination:&Path,rate:u32,channels:u16)->io::Result<Self>{
        let h=header(rate,channels,0)?;
        if destination.exists(){return Err(io::Error::new(io::ErrorKind::AlreadyExists,"WAV destination already exists"))}
        let mut partial=destination.as_os_str().to_os_string();partial.push(".partial");
        let partial=PathBuf::from(partial);
        let mut file=OpenOptions::new().write(true).create_new(true).open(&partial)?;
        file.write_all(&h)?;
        Ok(Self{writer:BufWriter::with_capacity(64*1024,file),partial,destination:destination.into(),rate,channels,len:0})
    }
    pub fn append(&mut self,pcm:&[u8])->io::Result<f32>{
        let len=self.len.checked_add(pcm.len() as u64).filter(|v|*v<=MAX_DATA).ok_or_else(||io::Error::new(io::ErrorKind::InvalidInput,"RIFF size exceeded"))?;
        if pcm.len()%(usize::from(self.channels)*2)!=0{return Err(io::Error::new(io::ErrorKind::InvalidInput,"unaligned PCM frame"))}
        self.writer.write_all(pcm)?;
        self.len=len;
        let peak=pcm.chunks_exact(2).map(|p|i16::from_le_bytes([p[0],p[1]]).unsigned_abs()).max().unwrap_or(0);
        Ok(f32::from(peak)/32768.0)
    }
    pub fn finish(mut self)->io::Result<u64>{
        self.writer.flush()?;
        self.writer.seek(SeekFrom::Start(0))?;
        self.writer.write_all(&header(self.rate,self.channels,self.len as u32)?)?;
        self.writer.flush()?;
        self.writer.get_ref().sync_all()?;
        drop(self.writer);
        if self.destination.exists(){return Err(io::Error::new(io::ErrorKind::AlreadyExists,"WAV destination already exists"))}
        fs::rename(&self.partial,&self.destination)?;
        Ok(self.len)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn streamed_pcm_matches_header_and_peak(){
        let d=tempfile::tempdir().unwrap();let path=d.path().join("segment.wav");
        let mut sink=WaveSink::create(&path,16000,1).unwrap();
        assert!(!path.exists());
        assert_eq!(sink.append(&[0,128,255,127]).unwrap(),1.0);
        assert!(sink.append(&[0]).is_err());
        assert_eq!(sink.append(&[1,0]).unwrap(),1.0/32768.0);
        assert_eq!(sink.finish().unwrap(),6);
        let bytes=fs::read(path).unwrap();
        assert_eq!(&bytes[..44],&header(16000,1,6).unwrap());
        assert_eq!(&bytes[44..],&[0,128,255,127,1,0]);
    }
    #[test]fn aborted_stream_is_not_published(){
        let d=tempfile::tempdir().unwrap();let path=d.path().join("a.wav");
        let mut sink=WaveSink::create(&path,16000,1).unwrap();sink.append(&[1,2]).unwrap();drop(sink);
        assert!(!path.exists());assert!(d.path().join("a.wav.partial").exists());
    }
}
