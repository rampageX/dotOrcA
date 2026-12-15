//! Explicit, one-row human approval. Never grants automatic deletion rights.
use super::*;
use crate::archive::{self,Receipt};
fn invalid(s:&str)->io::Error{io::Error::other(s.to_owned())}
fn target(source:&Path,output:&Path)->io::Result<PathBuf>{
    let ext=output.extension().and_then(|s|s.to_str()).ok_or_else(||invalid("Missing output extension"))?;
    if !["mp4","mkv"].iter().any(|e|ext.eq_ignore_ascii_case(e)){return Err(invalid("Unexpected output container"));}
    if source.extension().and_then(|e|e.to_str()).is_some_and(|e|e.eq_ignore_ascii_case(ext)){
        Ok(source.to_path_buf())
    }else{Ok(source.with_extension(ext))}
}
fn checked_pair(job:&Job,ffprobe:&Path)->io::Result<(PathBuf,PathBuf,PathBuf,Receipt)>{
    if !job.warning_replace_ready(){return Err(invalid("Not a warning archive candidate"));}
    let source=fs::canonicalize(&job.source)?;
    let output=fs::canonicalize(job.output.as_ref().ok_or_else(||invalid("No output"))?)?;
    let planned=job.destination.as_ref().ok_or_else(||invalid("No planned destination"))?;
    let mut name=planned.file_stem().ok_or_else(||invalid("No planned name"))?.to_os_string();
    name.push("_WARN.");name.push(planned.extension().ok_or_else(||invalid("No planned extension"))?);
    let expected=planned.with_file_name(name);
    if !archive::same_path(&expected,&output){return Err(invalid("Warning output no longer matches the recorded destination"));}
    let receipt=Receipt{source:archive::stamp(&source)?,output:archive::stamp(&output)?};
    if Some(receipt.source.length)!=job.source_bytes||Some(receipt.output.length)!=job.bytes||
        receipt.output.length==0||receipt.output.length>=receipt.source.length||
        (receipt.source.volume,receipt.source.index)==(receipt.output.volume,receipt.output.index){
        return Err(invalid("Recorded sizes or file identity do not match"));
    }
    if job.review_receipt.is_some_and(|old|old!=receipt){return Err(invalid("Source or warning output changed since encoding"));}
    let cancel=AtomicBool::new(false);
    let src=crate::media::probe(ffprobe,&source,&cancel)?;
    let out=crate::media::probe(ffprobe,&output,&cancel)?;
    // Existing v1 snapshots have no historical identity; verify all recorded
    // metadata and sizes, then require the explicit human confirmation.
    if job.review_receipt.is_none(){
        if job.source_info.as_ref().is_none_or(|old|old!=&text::media_summary(&src))||
            job.output_info.as_ref().is_none_or(|old|old!=&text::media_summary(&out)){
            return Err(invalid("Legacy review metadata differs or is missing; keep both files"));
        }
    }
    let settings=job.settings.ok_or_else(||invalid("Missing archive settings"))?;
    let plan=crate::budget::archive_plan(&src,settings.max_long_edge(),settings.frame_limit())
        .map_err(|e|invalid(&format!("Archive plan: {e:?}")))?;
    if let Some(issue)=archive::output_issue(&src,&out,&plan){return Err(invalid(&issue));}
    if archive::stamp(&source)?!=receipt.source||archive::stamp(&output)?!=receipt.output{
        return Err(invalid("Source or output changed during validation"));
    }
    let destination=target(&source,&output)?;
    if !archive::same_path(&source,&destination){
        match fs::symlink_metadata(&destination){
            Ok(_)=>return Err(io::Error::new(io::ErrorKind::AlreadyExists,"Replacement destination already exists")),
            Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e),
        }
    }
    Ok((source,output,destination,receipt))
}
fn clean_associated(view:&mut Job){
    // Only exact, identity-checked files produced by this task. Never glob
    // .dotorca-* folders or recursively remove contents of a NAS directory.
    let retained=std::mem::take(&mut view.retained_outputs);
    for path in retained{
        let stamp=view.retained_stamps.iter().find(|(p,_)|p==&path).map(|(_,s)|*s);
        let result=stamp.ok_or_else(||invalid("No recorded temporary file identity"))
            .and_then(|stamp|archive::remove_temp_checked(&path,stamp));
        match result{
            Ok(())=>{if let Some(dir)=path.parent(){let _=fs::remove_dir(dir);}},
            Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
            Err(e)=>{note(view,format!("Temporary output retained: {} | {e}",path.display()));view.retained_outputs.push(path);}
        }
    }
    view.retained_stamps.retain(|(p,_)|view.retained_outputs.contains(p));
}
pub(super) fn replace_warning(shared:&Shared,job:Arc<Job>,ffprobe:&Path){
    let result=checked_pair(&job,ffprobe).and_then(|(source,output,destination,receipt)|{
        // No destructive step starts if shutdown happened during validation.
        if shared.state.lock().unwrap_or_else(|e|e.into_inner()).closing{return Err(invalid("Application closing"));}
        let in_place=archive::same_path(&source,&destination);
        archive::commit_same_name(&source,&output,&destination,receipt,in_place).map(|outcome|(destination,outcome))
    });
    let mut view=(*job).clone();
    let notice=match result{
        Ok((destination,outcome))=>{
            view.output=Some(destination.clone());view.destination=Some(destination);
            view.source_deleted=outcome.original_deleted||outcome.original_replaced;
            view.archive_delete_error=outcome.warning;
            view.archive_receipt=None;view.review_receipt=None;
            if outcome.original_deleted&&view.archive_delete_error.is_none(){
                view.recovered_errors=false;view.manual_confirmed=true;
                view.detail.retain(|s|s!=text::en(Msg::ArchiveNoReceipt));
                note(&mut view,text::en(Msg::ReviewReplaced).into());
                clean_associated(&mut view);
                text::en(Msg::ReviewReplaced).into()
            }else{
                let warning=view.archive_delete_error.clone().unwrap_or_else(||"Original retained".into());
                note(&mut view,warning.clone());warning
            }
        }
        Err(e)=>{
            let warning=message!(ReviewReplaceFailed,e);
            view.archive_delete_error=Some(warning.clone());note(&mut view,warning.clone());warning
        }
    };
    let mut state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
    if let Some(entry)=state.entries.iter_mut().find(|e|e.view.id==job.id){
        entry.view=Arc::new(view);
        let record=Arc::clone(&entry.view);enqueue_log(&mut state,record);
    }
    state.archive_deleting=false;state.archive_notice=Some(notice);shared.ready.notify_all();
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn replacement_keeps_basename_and_container(){
        let root=std::env::temp_dir();
        let src=root.join("source.MP4");
        assert_eq!(target(&src,&root.join("source_WARN.mp4")).unwrap(),src);
        assert_eq!(target(&src,&root.join("source_WARN.MKV")).unwrap(),root.join("source.MKV"));
        assert!(target(&src,&root.join("source_WARN.exe")).is_err());
    }
    #[test] fn warning_approval_does_not_grant_automatic_delete(){
        let root=std::env::temp_dir();let mut j=Job::waiting(1,&root.join("a.mp4"));
        j.phase=Phase::Published;j.recovered_errors=true;j.settings=Some(Settings::archive(1920).unwrap());
        j.output=Some(root.join("a_WARN.mp4"));j.source_bytes=Some(100);j.bytes=Some(50);
        assert!(j.warning_replace_ready()&&!j.archive_delete_ready());
        j.phase=Phase::Failed;assert!(!j.warning_replace_ready());
    }
}
