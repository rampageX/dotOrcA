//! Explicit, one-row human approval. Never grants automatic deletion rights.
use super::*;
use crate::archive::{self,Receipt};
fn invalid(s:&str)->io::Error{io::Error::other(s.to_owned())}
fn target(source:&Path,output:&Path)->io::Result<PathBuf>{archive::replacement_target(source,output)}
fn checked_pair(job:&Job,ffprobe:&Path)->io::Result<(PathBuf,PathBuf,PathBuf,Receipt)>{
    if !job.warning_replace_ready(){return Err(invalid("Not an eligible warning replacement"));}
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
    let settings=job.settings.ok_or_else(||invalid("Missing replacement settings"))?;
    let mut plan=if settings.target()==Target::Archive{
        crate::budget::archive_plan(&src,settings.max_long_edge(),settings.frame_limit())
    }else{
        if !settings.normal_same_name()||job.review_receipt.is_none()||archive::unsupported_tracks(&src).next().is_some(){
            return Err(invalid("Normal same-name replacement is not verified"));
        }
        // Rebuild the original capacity plan, not the archive BPP plan.
        crate::budget::plan_with_fps(&src,settings.limit_bytes(receipt.source.length),settings.codec(),settings.max_long_edge(),settings.policy.allow_bpp_downscale,settings.frame_limit())
    }.map_err(|e|invalid(&format!("Replacement plan: {e:?}")))?;
    plan.preserve_metadata=settings.normal_same_name();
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
// Resolve a name even when its leaf does not exist yet (e.g. an alternate
// container destination). Reject inaccessible ancestry instead of guessing.
fn path_key(path:&Path)->io::Result<(PathBuf,Option<archive::Stamp>)>{
    match fs::canonicalize(path){
        Ok(real)=>{
            #[cfg(windows)]
            let stamp=Some(archive::stamp(&real)?);
            #[cfg(not(windows))]
            let stamp=None;
            Ok((real,stamp))
        }
        Err(e) if e.kind()==io::ErrorKind::NotFound=>{
            let parent=path.parent().filter(|p|*p!=path).ok_or_else(||invalid("Unresolved path"))?;
            let name=path.file_name().ok_or_else(||invalid("Unresolved filename"))?;
            // Parent may be a directory: canonicalize it without requesting
            // a regular-file stamp. Missing ancestors cannot identify an
            // alias of an existing directory; fail closed in that case.
            Ok((fs::canonicalize(parent)?.join(name),None))
        }
        Err(e)=>Err(e)
    }
}
fn paths_overlap(a:&(PathBuf,Option<archive::Stamp>),b:&(PathBuf,Option<archive::Stamp>))->bool{
    let names_match=if cfg!(windows){a.0.to_string_lossy().to_lowercase()==b.0.to_string_lossy().to_lowercase()}
        else{a.0==b.0};
    names_match||a.1.zip(b.1).is_some_and(|(a,b)|(a.volume,a.index)==(b.volume,b.index))
}
fn protected_paths(job:&Job,source:&Path,output:&Path,destination:&Path)->io::Result<Vec<(PathBuf,Option<archive::Stamp>)>>{
    let mut keys=Vec::new();
    for path in [source,output,destination].into_iter().chain(job.retained_outputs.iter().map(PathBuf::as_path)){
        // Missing obsolete staging files cannot be deleted by cleanup.
        if job.retained_outputs.iter().any(|p|p==path)&&
            fs::symlink_metadata(path).is_err_and(|e|e.kind()==io::ErrorKind::NotFound){continue;}
        keys.push(path_key(path)?);
    }
    Ok(keys)
}
fn check_queue_conflicts(shared:&Shared,job:&Job,source:&Path,output:&Path,destination:&Path)->io::Result<()>{
    // The admission gate is held from confirmation through publication.
    // Snapshot other tasks, including active tasks that just became terminal.
    let others={
        let state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if state.closing{return Err(invalid("Application closing"));}
        state.entries.iter().filter(|e|e.view.id!=job.id&&
            (!e.view.phase.finished()||state.active.iter().any(|(id,_)|*id==e.view.id)))
            .map(|e|(Arc::clone(&e.view),state.active.iter().any(|(id,_)|*id==e.view.id)))
            .collect::<Vec<_>>()
    };
    let protected=protected_paths(job,source,output,destination)?;
    for (other,active) in others{
        let conflict=||invalid(&message!(ReviewPathConflict,other.source.display()));
        let source_key=path_key(&other.source).map_err(|_|conflict())?;
        if protected.iter().any(|p|paths_overlap(p,&source_key)){return Err(conflict());}
        if !active{continue;}
        // An inspecting encoder may not yet know its output directory.
        // Do not speculate or allow a rename while its destination is unknown.
        let planned=other.destination.as_ref().ok_or_else(conflict)?;
        let mut candidates=vec![planned.clone()];
        if other.settings.is_some_and(|s|s.target()==Target::Archive){
            candidates.push(planned.with_extension("MP4"));
            candidates.push(planned.with_extension("MKV"));
            // Warnings are published at a sibling with _WARN suffix.
            for path in candidates.clone(){
                let Some(stem)=path.file_stem()else{return Err(conflict());};
                let mut name=stem.to_os_string();name.push("_WARN.");
                name.push(path.extension().ok_or_else(conflict)?);
                candidates.push(path.with_file_name(name));
            }
        }else{
            // Normal tolerant encodes also publish warning siblings.
            let mut name=planned.file_stem().ok_or_else(conflict)?.to_os_string();
            name.push("_WARN.");name.push(planned.extension().ok_or_else(conflict)?);
            candidates.push(planned.with_file_name(name));
        }
        candidates.extend(other.retained_outputs.iter().cloned());
        if let Some(path)=other.output.as_ref(){candidates.push(path.clone());}
        for path in candidates{
            let key=path_key(&path).map_err(|_|conflict())?;
            if protected.iter().any(|p|paths_overlap(p,&key)){return Err(conflict());}
        }
    }
    Ok(())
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
    let started=Instant::now();
    let mut report=|progress|{
        let mut state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
        if let Some(entry)=state.entries.iter_mut().find(|e|e.view.id==job.id){
            let view=Arc::make_mut(&mut entry.view);
            view.transfer=Some(progress);view.transfer_started=Some(started);
        }
    };
    report(pipeline::TransferProgress::stage(pipeline::TransferStage::Preparing));
    let result=checked_pair(&job,ffprobe).and_then(|(source,output,destination,receipt)|{
        check_queue_conflicts(shared,&job,&source,&output,&destination)?;
        // No destructive step starts if shutdown happened during validation.
        if shared.state.lock().unwrap_or_else(|e|e.into_inner()).closing{return Err(invalid("Application closing"));}
        let copy_required=source.parent()!=output.parent();
        archive::replace_original(&source,&output,&destination,receipt,copy_required,&AtomicBool::new(false),&mut report).map(|outcome|(destination,outcome))
    });
    let mut view=(*job).clone();
    view.transfer=None;view.transfer_started=None;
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
    // A manual review runs after encoding has finished: add its actual
    // work time once, never time spent waiting for approval or in the queue.
    record_elapsed(&mut view,started.elapsed());
    let mut state=shared.state.lock().unwrap_or_else(|e|e.into_inner());
    if let Some(entry)=state.entries.iter_mut().find(|e|e.view.id==job.id){
        entry.view=Arc::new(view);
        let record=Arc::clone(&entry.view);enqueue_log(&mut state,record);
    }
    state.archive_notice=Some(notice);shared.ready.notify_all();
}
fn record_elapsed(view:&mut Job,elapsed:Duration){
    view.elapsed=view.elapsed.map(|previous|previous.saturating_add(elapsed));
    note(view,message!(TransferElapsed,format!("{:.1}",elapsed.as_secs_f64())));
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn manual_review_adds_elapsed_once_without_inventing_missing_encoding_time(){
        let mut job=Job::waiting(1,Path::new("sample.mp4"));
        job.elapsed=Some(Duration::from_secs(100));
        record_elapsed(&mut job,Duration::from_millis(12500));
        assert_eq!(job.elapsed,Some(Duration::from_millis(112500)));
        assert_eq!(job.detail.last().unwrap(),&message!(TransferElapsed,"12.5"));
        job.elapsed=None;
        record_elapsed(&mut job,Duration::from_secs(2));
        assert_eq!(job.elapsed,None);
    }
    #[test] fn replacement_keeps_basename_and_container(){
        let root=std::env::temp_dir();
        let src=root.join("source.MP4");
        assert_eq!(target(&src,&root.join("source_WARN.mp4")).unwrap(),src);
        assert_eq!(target(&src,&root.join("source_WARN.MKV")).unwrap(),root.join("source.MKV"));
        assert!(target(&src,&root.join("source_WARN.exe")).is_err());
    }
    #[test] fn conflict_gate_detects_source_alias_and_alternate_destination(){
        let dir=std::env::temp_dir().join(format!("orca-review-conflict-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);fs::create_dir_all(&dir).unwrap();
        let src=dir.join("a.mp4");let warn=dir.join("a_WARN.mp4");let dest=dir.join("a.mkv");
        fs::write(&src,b"123456").unwrap();fs::write(&warn,b"123").unwrap();
        let job=Job::waiting(1,&src);
        let shared=Shared::default();
        {
            let mut state=shared.state.lock().unwrap();
            state.archive_deleting=true;
            let mut other=Job::waiting(2,&warn);other.phase=Phase::Ready;
            state.entries.push(Entry{view:Arc::new(other),cancel:Arc::new(AtomicBool::new(false))});
        }
        assert!(check_queue_conflicts(&shared,&job,&src,&warn,&dest).is_err());
        let unrelated=dir.join("b.mp4");fs::write(&unrelated,b"123").unwrap();
        {
            let mut state=shared.state.lock().unwrap();
            let other=Arc::make_mut(&mut state.entries[0].view);other.source=unrelated.clone();
            other.phase=Phase::Encoding;other.destination=Some(dir.join("a.MP4"));
            other.settings=Some(Settings::archive(1920).unwrap());
            state.active.push((2,"b".into()));
        }
        // On case-sensitive test hosts, the planned archive fallback must
        // still be considered; match the actual candidate's case exactly.
        let destination=dir.join("a.MKV");
        assert!(check_queue_conflicts(&shared,&job,&src,&warn,&destination).is_err());
        {
            let mut state=shared.state.lock().unwrap();
            Arc::make_mut(&mut state.entries[0].view).destination=Some(dir.join("b.mp4"));
        }
        assert!(check_queue_conflicts(&shared,&job,&src,&warn,&dest).is_ok());
        #[cfg(windows)]{
            let alias=dir.join("alias.mp4");fs::hard_link(&src,&alias).unwrap();
            let mut state=shared.state.lock().unwrap();
            Arc::make_mut(&mut state.entries[0].view).source=alias;
            drop(state);
            assert!(check_queue_conflicts(&shared,&job,&src,&warn,&dest).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }
    #[test] fn warning_approval_does_not_grant_automatic_delete(){
        let root=std::env::temp_dir();let mut j=Job::waiting(1,&root.join("a.mp4"));
        j.phase=Phase::Published;j.recovered_errors=true;j.settings=Some(Settings::archive(1920).unwrap());
        j.output=Some(root.join("a_WARN.mp4"));j.source_bytes=Some(100);j.bytes=Some(50);
        assert!(j.warning_replace_ready()&&!j.archive_delete_ready());
        j.settings=Some(Settings::percentage(50,crate::budget::Codec::Hevc,1920).unwrap().with_normal_same_name(true));
        assert!(!j.warning_replace_ready());
        let stamp=|index,length|archive::Stamp{volume:1,index,length,created:1,modified:1};
        j.review_receipt=Some(Receipt{source:stamp(1,100),output:stamp(2,50)});
        assert!(j.warning_replace_ready()&&!j.archive_delete_ready());
        j.settings=Some(Settings::percentage(50,crate::budget::Codec::Hevc,1920).unwrap());
        assert!(!j.warning_replace_ready());
        j.phase=Phase::Failed;assert!(!j.warning_replace_ready());
    }
}
