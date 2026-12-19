use super::*;

fn test_root() -> Stage {
    Stage::create(&std::env::temp_dir()).unwrap()
}

#[test]
fn publish_is_no_clobber_and_cancellation_cleans_stage() {
    let root = test_root();
    let stage = Stage::create(&root.0).unwrap();
    let staging_dir = stage.0.clone();
    let input = stage.0.join("source");
    let output = root.0.join("destination.mp4");
    fs::write(&input, b"verified").unwrap();
    let cancel = AtomicBool::new(true);
    assert!(matches!(
        publish(&input, &output, &cancel),
        Err(Error::Cancelled)
    ));
    assert!(!output.exists());
    cancel.store(false, Ordering::Release);
    fs::write(&output, b"existing").unwrap();
    assert!(matches!(
        publish(&input, &output, &cancel),
        Err(Error::DestinationExists)
    ));
    assert_eq!(fs::read(&output).unwrap(), b"existing");
    fs::remove_file(&output).unwrap();
    publish(&input, &output, &cancel).unwrap();
    drop(stage);
    assert_eq!(fs::read(&output).unwrap(), b"verified");
    assert!(!staging_dir.exists());
    assert!(matches!(
        io_error(io::ErrorKind::StorageFull.into(), &cancel),
        Error::DiskFull
    ));
}

fn tool(name: &str) -> PathBuf {
    let path = std::env::var_os(name).unwrap_or_else(|| panic!("{name} required"));
    fs::canonicalize(path).unwrap()
}

fn run_fixture(tool: &Path, args: &[&str], path: &Path) {
    let request = Request::new(tool)
        .args(args.iter().copied())
        .args([path.as_os_str()]);
    let out = process::run(&request, &AtomicBool::new(false)).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr.bytes)
    );
}

#[test]
#[ignore = "S06 CI supplies external FFmpeg and FFprobe"]
fn production_special_path_vfr_audio_and_hdr() {
    decision::allow_fixture_fallback();
    let root = test_root();
    let ffmpeg = tool("DOTORCA_TEST_FFMPEG");
    let ffprobe = tool("DOTORCA_TEST_FFPROBE");
    let cancel = AtomicBool::new(false);
    // Actual FFmpeg filter regression: duplicate and backward PTS are
    // corrected by one tick; increasing PTS and VFR gaps stay untouched.
    let filter=format!("settb=expr=1/90000,setpts='if(eq(N,0),100,if(eq(N,1),3103,if(eq(N,2),3103,if(eq(N,3),3055,7000+N*3003))))',{},showinfo",monotonic_pts_filter(1,90000));
    let pts_test=Request::new(&ffmpeg).args(["-hide_banner","-loglevel","info","-xerror","-f","lavfi","-i","testsrc2=size=64x64:rate=30:duration=0.2","-vf",&filter,"-fps_mode","passthrough","-enc_time_base","1:90000","-f","null","-"]);
    let pts_out=process::run(&pts_test,&cancel).unwrap();
    let stderr=String::from_utf8_lossy(&pts_out.stderr.bytes);
    assert!(pts_out.status.success(),"{stderr}");
    let actual:Vec<i64>=stderr.lines().filter_map(|line|line.split_once(" pts:").and_then(|(_,tail)|tail.split_whitespace().next()?.parse().ok())).collect();
    assert_eq!(actual,vec![100,3103,3104,3105,19012,22015],"{stderr}");
    let mut detector = Detector::default();
    let source = root.0.join("小K 的鹅腿坟场 & (黑洞) ^ % !.avi");
    let destination = root.0.join("-输出 🎬 & ( ) ^ % !.mp4");
    run_fixture(
        &ffmpeg,
        &[
            "-hide_banner",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25:duration=2",
            "-c:v",
            "ffv1",
            "-f",
            "avi",
        ],
        &source,
    );
    // The actual special-character fixture must have metadata while still
    // queued, without starting any encoder.
    let preview_root=test_root();
    let queue=crate::queue::Queue::portable(preview_root.0.clone()).unwrap();
    queue.add_with_paths(&source,crate::queue::Paths{
        tools:Some(ffprobe.parent().unwrap().into()),..crate::queue::Paths::default()
    }).unwrap();
    let deadline=Instant::now()+Duration::from_secs(40);
    loop {
        let jobs=queue.snapshot();
        let job=&jobs[0];
        assert_eq!(job.phase,crate::queue::Phase::Waiting);
        if !job.source_meta_pending {
            assert!(job.source_info.as_deref().unwrap_or_default().contains("320 × 180"),"{job:?}");
            assert!(job.source_video.as_deref().unwrap_or_default().contains("320 × 180"),"{job:?}");
            break;
        }
        assert!(Instant::now()<deadline,"{job:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    queue.shutdown();
    let mut request = EncodeRequest {
        source: &source,
        destination: &destination,
        ffmpeg: &ffmpeg,
        ffprobe: &ffprobe,
        limit_bytes: 180_000,
        codec: Codec::H264,
        max_long_edge: 256,
        frame_limit: budget::FrameLimit::Original,
        policy: CompressionPolicy::strict(),
        timeout: Duration::from_secs(60),
    };
    let logs = |e: Event<'_>| match e {
        Event::Decision(_) => {}
        _ => eprintln!("{e:?}"),
    };
    let first = encode(&request, &mut detector, &cancel, logs).unwrap();
    assert!(first.bytes <= request.limit_bytes && first.bytes > 0);
    // Encode the same actual 8-bit fixture through the two 10-bit output policies.
    for codec in [Codec::Hevc,Codec::Av1] {
        let promoted=root.0.join(format!("{}-main10.mp4",codec.label()));
        // Give each conversion its own request and lifetime; the reusable
        // outer request must never borrow a loop-local destination.
        let promoted_request = EncodeRequest {
            source: request.source,
            destination: &promoted,
            ffmpeg: request.ffmpeg,
            ffprobe: request.ffprobe,
            // This fixture checks depth, not the tight-capacity retry policy
            // already covered by the original regression cases.
            limit_bytes: 300_000,
            codec,
            max_long_edge: request.max_long_edge,
            frame_limit: request.frame_limit,
            policy: request.policy,
            timeout: request.timeout,
        };
        let encoded=encode(&promoted_request,&mut detector,&cancel,logs).unwrap();
        assert!(encoded.bytes>0 && encoded.bytes<=promoted_request.limit_bytes);
        let info=media::probe(&ffprobe,&promoted,&cancel).unwrap();
        assert_eq!(info.streams[0].bit_depth,Some(10));
        fs::remove_file(&promoted).unwrap();
    }
    let cancel_out = root.0.join("cancelled.mp4");
    request.destination = &cancel_out;
    assert!(matches!(
        encode(
            &request,
            &mut detector,
            &cancel,
            |event| {
                if matches!(event, Event::Encoding { .. }) {
                    cancel.store(true, Ordering::Release);
                }
            },
        ),
        Err(Error::Cancelled)
    ));
    assert!(!cancel_out.exists());
    cancel.store(false, Ordering::Release);
    request.destination = &destination;
    let existing = fs::read(&destination).unwrap();
    assert!(matches!(
        encode(&request, &mut detector, &cancel, |_| {}),
        Err(Error::DestinationExists)
    ));
    request.destination = &source;
    assert!(matches!(
        encode(&request, &mut detector, &cancel, |_| {}),
        Err(Error::InvalidDestination)
    ));
    assert_eq!(fs::read(&destination).unwrap(), existing);
    let hdr = root.0.join("HDR 🎬 & ( ) ^ % !.mp4");
    let hdr_out = root.0.join("HLG output.mp4");
    run_fixture(
        &ffmpeg,
        &[
            "-hide_banner",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25:duration=2",
            "-itsoffset",
            "0.12",
            "-f",
            "lavfi",
            "-i",
            "sine=sample_rate=48000:duration=1.75",
            "-vf",
            "select='not(eq(mod(n,5),2))',setsar=4/3,format=yuv420p10le",
            "-fps_mode",
            "passthrough",
            "-c:v",
            "libx265",
            "-x265-params",
            "pools=1:frame-threads=1",
            "-color_range",
            "tv",
            "-colorspace",
            "bt2020nc",
            "-color_primaries",
            "bt2020",
            "-color_trc",
            "arib-std-b67",
            "-c:a",
            "aac",
            "-f",
            "mp4",
        ],
        &hdr,
    );
    request.source = &hdr;
    request.destination = &hdr_out;
    request.codec = Codec::Hevc;
    let first = encode(&request, &mut detector, &cancel, logs).unwrap();
    assert!(first.bytes <= request.limit_bytes);
    request.destination = &hdr;
    assert!(matches!(
        encode(&request, &mut detector, &cancel, |_| {}),
        Err(Error::DestinationExists)
    ));
    let pq = root.0.join("HDR10 source.mp4");
    let pq_out = root.0.join("HDR10 output.mp4");
    run_fixture(
        &ffmpeg,
        &[
            "-hide_banner",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25:duration=1",
            "-pix_fmt",
            "yuv420p10le",
            "-c:v",
            "libx265",
            "-x265-params",
            "pools=1:frame-threads=1:log-level=none:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50):max-cll=1000,400",
            "-color_trc",
            "smpte2084",
            "-color_primaries",
            "bt2020",
            "-colorspace",
            "bt2020nc",
        ],
        &pq,
    );
    request.source = &pq;
    request.destination = &pq_out;
    let first = encode(&request, &mut detector, &cancel, logs).unwrap();
    assert!(first.bytes <= request.limit_bytes);

    let pq_result = media::probe(&ffprobe, &pq_out, &cancel).unwrap();
    assert_eq!(pq_result.streams[0].hdr, Hdr::Pq);
    assert_eq!(pq_result.streams[0].bit_depth, Some(10));

    let av1_out = root.0.join("AV1 HLG output.mp4");
    request.source = &hdr;
    request.destination = &av1_out;
    request.codec = Codec::Av1;
    let first = encode(&request, &mut detector, &cancel, logs).unwrap();
    assert!(first.bytes <= request.limit_bytes);

    let interlaced = root.0.join("50 fields with subtitles.mkv");
    let subtitles = root.0.join("captions.srt");
    fs::write(&subtitles, "1\n00:00:00,200 --> 00:00:01,800\nTest text\n").unwrap();
    let fixture = Request::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=50:duration=2",
            "-i",
        ])
        .args([subtitles.as_os_str()])
        .args([
            "-vf",
            "tinterlace=interleave_top",
            "-c:v",
            "mpeg2video",
            "-flags:v",
            "+ilme+ildct",
            "-c:s",
            "srt",
        ])
        .args([interlaced.as_os_str()]);
    let fixture = process::run(&fixture, &cancel).unwrap();
    assert!(fixture.status.success(), "{:?}", fixture.stderr);
    // Exercise the actual archive mux command and lossless remux with a
    // real subtitle-bearing fixture; CI software route only.
    {
        let info=media::probe(&ffprobe,&interlaced,&cancel).unwrap();
        let plan=budget::archive_plan(&info,256,budget::FrameLimit::Original).unwrap();
        let mut clock=timeline::Clock::from_stream(plan.source).unwrap();
        clock.den=clock.den.saturating_mul(2);
        let mkv=root.0.join("archive fixture.mkv");
        let fixed=root.0.join("archive remux.mkv");
        let req=EncodeRequest{source:&interlaced,destination:&mkv,ffmpeg:&ffmpeg,ffprobe:&ffprobe,
            limit_bytes:plan.limit_bytes,codec:Codec::Av1,max_long_edge:256,frame_limit:budget::FrameLimit::Original,
            policy:CompressionPolicy::strict(),timeout:Duration::from_secs(60)};
        let command=encode_command(&req,&info,&plan,clock,true,Route::Software,None,None,false,plan.video_bps,&mkv);
        assert!(command.args.windows(2).any(|p|p[0]=="-f"&&p[1]=="matroska"));
        assert!(!command.args.iter().any(|a|a=="-movflags"||a=="-video_track_timescale"));
        run_encoder(&command,"archive fixture",&cancel).unwrap();
        let result=media::probe(&ffprobe,&mkv,&cancel).unwrap();
        assert_eq!(result.streams[1].codec.as_deref(),Some("subrip"));
        assert!(crate::archive::valid_output(&info,&result,&plan),"{:?}",crate::archive::output_issue(&info,&result,&plan));
        remux(&req,&mkv,&fixed,&cancel,false).unwrap();
        let result=media::probe(&ffprobe,&fixed,&cancel).unwrap();
        assert!(crate::archive::valid_output(&info,&result,&plan),"{:?}",crate::archive::output_issue(&info,&result,&plan));
        fs::remove_file(mkv).unwrap();fs::remove_file(fixed).unwrap();
    }
    // Actual MP4 timecode data stream: the main video timecode survives
    // both normal same-name and archive encoding, including hybrid MP4.
    {
        let dir=test_root();
        let input=dir.0.join("timecode.mp4");
        run_fixture(&ffmpeg,&["-v","error","-f","lavfi","-i","testsrc2=size=160x96:rate=25:duration=2","-c:v","libx264","-crf","0","-timecode","01:02:03:04"],&input);
        let info=media::probe(&ffprobe,&input,&cancel).unwrap();
        assert!(info.streams.iter().any(|s|crate::archive::is_timecode(&info,s)));
        assert!(crate::archive::unsupported_tracks(&info).next().is_none());
        for archive in [false,true]{
            let output=dir.0.join(if archive{"archive.mp4"}else{"normal.mp4"});
            let mut plan=if archive{budget::archive_plan(&info,1920,budget::FrameLimit::Original).unwrap()}
                else{budget::plan_with_fps(&info,info.size_bytes.unwrap()/2,Codec::H264,1920,true,budget::FrameLimit::Original).unwrap()};
            plan.preserve_metadata=true;
            let clock=timeline::Clock::from_stream(plan.source).unwrap();
            let req=EncodeRequest{source:&input,destination:&output,ffmpeg:&ffmpeg,ffprobe:&ffprobe,limit_bytes:plan.limit_bytes,
                codec:plan.codec,max_long_edge:1920,frame_limit:budget::FrameLimit::Original,policy:CompressionPolicy::strict(),timeout:Duration::from_secs(60)};
            let cmd=encode_command(&req,&info,&plan,clock,false,Route::Software,None,None,false,plan.video_bps,&output);
            assert!(!cmd.args.iter().any(|a|a=="+faststart"));
            run_encoder(&cmd,"timecode fixture",&cancel).unwrap();
            let out=media::probe(&ffprobe,&output,&cancel).unwrap();
            assert!(crate::archive::valid_output(&info,&out,&plan),"{:?}",crate::archive::output_issue(&info,&out,&plan));
            assert_eq!(crate::archive::video(&out).unwrap().raw["tags"]["timecode"].as_str(),Some("01:02:03:04"));
            assert!(out.streams.iter().any(|s|crate::archive::is_timecode(&out,s)));
            let web=dir.0.join(if archive{"archive-web.mp4"}else{"normal-web.mp4"});
            let web_req=EncodeRequest{policy:CompressionPolicy{web_optimize:true,..req.policy},..req};
            let cmd=encode_command(&web_req,&info,&plan,clock,false,Route::Software,None,None,false,plan.video_bps,&web);
            assert!(cmd.args.windows(2).any(|p|p[0]=="-movflags"&&p[1]=="+faststart"));
            run_encoder(&cmd,"WEB optimized timecode fixture",&cancel).unwrap();
            let moov=|bytes:&[u8]|bytes.windows(4).position(|p|p==b"moov").unwrap();
            let mdat=|bytes:&[u8]|bytes.windows(4).position(|p|p==b"mdat").unwrap();
            let bytes=fs::read(&web).unwrap();
            assert!(moov(&bytes)<mdat(&bytes));
            let bytes=fs::read(&output).unwrap();
            assert!(mdat(&bytes)<moov(&bytes));
            let out=media::probe(&ffprobe,&web,&cancel).unwrap();
            assert!(crate::archive::valid_output(&info,&out,&plan),"{:?}",crate::archive::output_issue(&info,&out,&plan));
            assert_eq!(crate::archive::video(&out).unwrap().raw["tags"]["timecode"].as_str(),Some("01:02:03:04"));
            if hybrid_supported(&ffmpeg,&cancel){
                let hybrid=dir.0.join(if archive{"archive-hybrid.mp4"}else{"normal-hybrid.mp4"});
                let mut cmd=encode_command(&req,&info,&plan,clock,false,Route::Software,None,None,false,plan.video_bps,&hybrid);
                let at=cmd.args.len()-1;
                cmd.args.splice(at..at,["-movflags".into(),"+hybrid_fragmented+frag_keyframe".into()]);
                run_encoder(&cmd,"hybrid timecode fixture",&cancel).unwrap();
                let out=media::probe(&ffprobe,&hybrid,&cancel).unwrap();
                assert!(crate::archive::valid_output(&info,&out,&plan),"{:?}",crate::archive::output_issue(&info,&out,&plan));
                assert_eq!(crate::archive::video(&out).unwrap().raw["tags"]["timecode"].as_str(),Some("01:02:03:04"));
            }
        }
    }
    // Real MP4 cover and chapter reference fixture. Exercise the same
    // production mapping and validation, not a separate test-only mux path.
    {
        let extra=test_root();
        let base=extra.0.join("base.mp4");let png=extra.0.join("cover.png");
        let chapters=extra.0.join("chapters.txt");let input=extra.0.join("fixture.mp4");
        let output=extra.0.join("fixture_WARN.mp4");let fixed=extra.0.join("remux.mp4");
        run_fixture(&ffmpeg,&["-v","error","-f","lavfi","-i","testsrc2=size=160x96:rate=24:duration=2","-c:v","libx264","-crf","0"],&base);
        run_fixture(&ffmpeg,&["-v","error","-f","lavfi","-i","color=red:size=32x32","-frames:v","1","-threads","1"],&png);
        fs::write(&chapters,";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=One\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Two\n").unwrap();
        let make=Request::new(&ffmpeg).args(["-v","error","-i"]).args([base.as_os_str()]).args(["-i"]).args([png.as_os_str()]).args(["-i"]).args([chapters.as_os_str()])
            .args(["-map","0:v","-map","1:v","-map_chapters","2","-c","copy","-disposition:v:1","attached_pic"]).args([input.as_os_str()]);
        run_encoder(&make,"extra-track fixture",&cancel).unwrap();
        let info=media::probe(&ffprobe,&input,&cancel).unwrap();
        assert!(crate::archive::chapter_track(&info).is_some(),"{:?}",info.raw);
        assert!(crate::archive::unsupported_tracks(&info).next().is_none());
        let plan=budget::archive_plan(&info,1920,budget::FrameLimit::Original).unwrap();
        let clock=timeline::Clock::from_stream(plan.source).unwrap();
        let req=EncodeRequest{source:&input,destination:&output,ffmpeg:&ffmpeg,ffprobe:&ffprobe,limit_bytes:plan.limit_bytes,
            codec:Codec::Av1,max_long_edge:1920,frame_limit:budget::FrameLimit::Original,policy:CompressionPolicy::strict(),timeout:Duration::from_secs(60)};
        let cmd=encode_command(&req,&info,&plan,clock,false,Route::Software,None,None,false,plan.video_bps,&output);
        assert!(cmd.args.windows(2).any(|p|p[0]=="-movie_timescale"&&p[1]=="1000"));
        assert!(cmd.args.windows(2).any(|p|p[0]=="-c:v:1"&&p[1]=="copy"));
        run_encoder(&cmd,"archive cover fixture",&cancel).unwrap();
        let out=media::probe(&ffprobe,&output,&cancel).unwrap();
        assert!(crate::archive::valid_output(&info,&out,&plan),"{:?}",crate::archive::output_issue(&info,&out,&plan));
        assert!(out.streams.iter().any(crate::archive::cover));
        remux(&req,&output,&fixed,&cancel,true).unwrap();
        let repaired=media::probe(&ffprobe,&fixed,&cancel).unwrap();
        assert!(crate::archive::valid_output(&info,&repaired,&plan),"{:?}",crate::archive::output_issue(&info,&repaired,&plan));
        #[cfg(windows)]
        {
            // Normal same-name retains its capacity plan (H.264, not BPP
            // AV1), with actual cover/chapters verified before replacement.
            let normal=extra.0.join("normal.MP4");
            fs::copy(&input,&normal).unwrap();
            let old_size=fs::metadata(&normal).unwrap().len();
            let normal_req=EncodeRequest{source:&normal,destination:&normal,codec:Codec::H264,
                limit_bytes:old_size/2,..req};
            let saved=encode_queued_with_progress(&normal_req,&mut detector,&cancel,|_|{},None,false,true,false).unwrap();
            assert!(saved.archive_original_deleted&&saved.archive_original_replaced&&!saved.recovered_errors);
            assert!(saved.bytes<=normal_req.limit_bytes&&saved.bytes<old_size);
            assert!(saved.archive_receipt.is_none());
            let after=media::probe(&ffprobe,&normal,&cancel).unwrap();
            let mut normal_plan=budget::plan_with_fps(&info,normal_req.limit_bytes,Codec::H264,1920,true,budget::FrameLimit::Original).unwrap();
            normal_plan.preserve_metadata=true;
            assert!(crate::archive::output_issue(&info,&after,&normal_plan).is_none(),"{:?}",crate::archive::output_issue(&info,&after,&normal_plan));

            // Different destination must not overwrite another existing file.
            let original=extra.0.join("normal-other.mp4");
            fs::copy(&input,&original).unwrap();
            let destination=extra.0.join("elsewhere");fs::create_dir(&destination).unwrap();
            let destination=destination.join("normal-other.mp4");
            fs::write(&destination,b"third file").unwrap();
            let req2=EncodeRequest{source:&original,destination:&destination,..normal_req};
            assert!(matches!(encode_queued_with_progress(&req2,&mut detector,&cancel,|_|{},None,false,true,false),Err(Error::DestinationExists)));
            assert_eq!(fs::metadata(&original).unwrap().len(),old_size);
            assert_eq!(fs::read(&destination).unwrap(),b"third file");
            fs::remove_file(&destination).unwrap();
            let saved=encode_queued_with_progress(&req2,&mut detector,&cancel,|_|{},None,false,true,false).unwrap();
            assert!(saved.archive_original_deleted&&saved.archive_original_replaced&&original.is_file());
            assert!(!destination.exists());
            assert_eq!(fs::canonicalize(&saved.path).unwrap(),fs::canonicalize(&original).unwrap());
            let returned=media::probe(&ffprobe,&original,&cancel).unwrap();
            assert!(crate::archive::valid_output(&info,&returned,&normal_plan));

            // A normal warning is manually confirmed with its frozen
            // percentage plan and real recorded file identities.
            let checked_source=extra.0.join("normal-review.mp4");
            let checked_output=destination.parent().unwrap().join("normal-review_WARN.mp4");
            fs::copy(&input,&checked_source).unwrap();
            fs::copy(&normal,&checked_output).unwrap();
            let identity=|path:&Path|{let s=crate::archive::stamp(path).unwrap();
                serde_json::json!([s.volume,s.index,s.length,s.created,s.modified])};
            let raw=serde_json::json!({"version":1,"tasks":[{
                "source":checked_source,"failed":false,"source_bytes":old_size,
                "settings":{"target":{"percent":50},"codec":"H264","edge":1920,"fps":0,"retry":0,"budget":95,"peak":120,"vbv":200,"bpp":true,"recover":true,"same_name":false,"normal_same_name":true},
                "output":checked_output,"bytes":fs::metadata(&checked_output).unwrap().len(),"destination":checked_output.with_file_name("normal-review.mp4"),
                "detail":[],"recovered_errors":true,"retained_outputs":[],
                "review_identity":[identity(&checked_source),identity(&checked_output)]
            }]});
            let review_queue=crate::queue::Queue::portable(extra.0.clone()).unwrap();
            assert_eq!(review_queue.restore_review(raw.to_string().as_bytes()).unwrap(),1);
            let review=review_queue.snapshot().pop().unwrap();
            assert!(review.warning_replace_ready()&&!review.archive_delete_ready());
            review_queue.confirm_warning(review.id,ffprobe.clone()).unwrap();
            let deadline=Instant::now()+Duration::from_secs(30);
            while review_queue.archive_delete_status().1{
                assert!(Instant::now()<deadline,"Normal warning replacement timed out");
                std::thread::sleep(Duration::from_millis(20));
            }
            let reviewed=review_queue.snapshot().pop().unwrap();
            assert!(reviewed.manual_confirmed()&&reviewed.source_deleted&&!reviewed.recovered_errors,"{reviewed:?}");
            assert!(!checked_output.exists()&&checked_source.is_file());
            review_queue.shutdown();

            // Old persisted rows lack a historical receipt. Confirm only
            // after comparing both recorded media summaries and exact sizes.
            let stage=extra.0.join(".dotorca-123-4");fs::create_dir(&stage).unwrap();
            let partial=stage.join("encoded.mp4");fs::write(&partial,b"old partial").unwrap();
            let stamp=crate::archive::stamp(&partial).unwrap();
            assert!(out.size_bytes.unwrap()<info.size_bytes.unwrap());
            let raw=serde_json::json!({"version":1,"tasks":[{
                "source":input,"failed":false,"source_bytes":info.size_bytes,
                "settings":{"target":{"archive":true},"codec":"AV1","edge":1920,"fps":0,"retry":10,"budget":95,"peak":120,"vbv":200,"bpp":true,"recover":true,"same_name":true},
                "output":output,"bytes":out.size_bytes,"destination":input,"detail":[],"recovered_errors":true,
                "retained_outputs":[partial],"retained_identities":[[partial,[stamp.volume,stamp.index,stamp.length,stamp.created,stamp.modified]]],
                "source_info":crate::text::media_summary(&info),"output_info":crate::text::media_summary(&out)
            }]});
            let queue=crate::queue::Queue::portable(extra.0.clone()).unwrap();
            assert_eq!(queue.restore_review(raw.to_string().as_bytes()).unwrap(),1);
            let job=queue.snapshot().pop().unwrap();
            assert!(job.warning_replace_ready()&&!job.archive_delete_ready());
            queue.confirm_warning(job.id,ffprobe.clone()).unwrap();
            let deadline=Instant::now()+Duration::from_secs(30);
            while queue.archive_delete_status().1{
                assert!(Instant::now()<deadline,"Manual review replacement timed out");
                std::thread::sleep(Duration::from_millis(20));
            }
            let job=queue.snapshot().pop().unwrap();
            assert!(job.manual_confirmed()&&job.source_deleted&&!job.recovered_errors,"{job:?}");
            assert!(!output.exists()&&!partial.exists()&&!stage.exists());
            assert_eq!(fs::metadata(&input).unwrap().len(),out.size_bytes.unwrap());
            queue.shutdown();
        }
    }
    // Real long chapter regression: sparse media avoids hours of frames.
    // A 1100-second chapter exceeds INT_MAX at a 10 MHz movie timescale.
    // Rebuild chapters from the original, never from corrupted output.
    {
        let dir=test_root();
        let base=dir.0.join("base.mp4");let meta=dir.0.join("chapter.txt");let original=dir.0.join("original.mp4");
        let broken=dir.0.join("chapterless.mp4");let repaired=dir.0.join("repaired.mp4");
        run_fixture(&ffmpeg,&["-v","error","-f","lavfi","-i","testsrc2=size=64x64:rate=1:duration=2","-c:v","libx264","-crf","0"],&base);
        fs::write(&meta,";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1100000\ntitle=One\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=1100000\nEND=2200000\ntitle=Two\n").unwrap();
        let make=Request::new(&ffmpeg).args(["-v","error","-i"]).args([base.as_os_str()]).args(["-i"]).args([meta.as_os_str()])
            .args(["-map","0:v","-map_chapters","1","-c","copy","-movie_timescale","1000"]).args([original.as_os_str()]);
        run_encoder(&make,"long chapters fixture",&cancel).unwrap();
        let make=Request::new(&ffmpeg).args(["-v","error","-i"]).args([original.as_os_str()])
            .args(["-map","0:v","-map_chapters","-1","-c","copy"]).args([broken.as_os_str()]);
        run_encoder(&make,"chapterless fixture",&cancel).unwrap();
        let info=media::probe(&ffprobe,&original,&cancel).unwrap();
        let req=EncodeRequest{source:&original,destination:&repaired,ffmpeg:&ffmpeg,ffprobe:&ffprobe,limit_bytes:100_000_000,
            codec:Codec::Av1,max_long_edge:1920,frame_limit:budget::FrameLimit::Original,policy:CompressionPolicy::strict(),timeout:Duration::from_secs(60)};
        remux(&req,&broken,&repaired,&cancel,true).unwrap();
        let out=media::probe(&ffprobe,&repaired,&cancel).unwrap();
        let signature=|m:&MediaInfo|m.raw["chapters"].as_array().unwrap().iter().map(|c|(c["start_time"].clone(),c["end_time"].clone(),c["tags"]["title"].clone())).collect::<Vec<_>>();
        assert_eq!(signature(&info),signature(&out));
        assert_eq!(out.raw["chapters"][1]["end_time"].as_str(),Some("2200.000000"));
    }
    // This hardware-decoder format regression targets the Windows application.
    // The Ubuntu runner's FFmpeg build corrupts its heap in the synthetic
    // interlaced semiplanar swscale graph (runs 45936169358, 45937254105).
    // Keep this real graph test on Windows; Linux still runs the original
    // interlaced encode and all remaining pipeline regressions below.
    #[cfg(windows)]
    {
        // Reproduce the actual hardware-decoder output formats even on CI
        // without a GPU. Use the production filter chain and strict +pix_fmt.
        let mut info = media::probe(&ffprobe, &interlaced, &cancel).unwrap();
        // Use field/chroma-aligned synthetic dimensions for the semiplanar
        // swscale fixture, independent of the original 320x180 real encode.
        info.streams[0].height=Some(192);
        for (input, depth, output) in [("nv12",8,"p010le"),("p010le",10,"p010le")] {
            info.streams[0].bit_depth=Some(depth);
            let plan=budget::plan(&info,1_048_576,Codec::Hevc,256).unwrap();
            let graph=video_filter(&plan,true,output);
            let fixture=format!("testsrc2=size=320x192:rate=50:duration=1,tinterlace=interleave_top,scale=iw:ih:interl=1,format={input}");
            let cmd=Request::new(&ffmpeg).args(["-hide_banner","-v","error","-xerror","-f","lavfi","-i",&fixture,
                "-vf",&graph,"-pix_fmt",&format!("+{output}"),"-c:v","wrapped_avframe","-f","null","-"]);
            let result=process::run(&cmd,&cancel).unwrap();
            assert!(result.status.success(),"{input}: {}",String::from_utf8_lossy(&result.stderr.bytes));
        }
    }
    // Real encode: post-BWDIF frame selection keeps 25 of 50 fields per second,
    // progressive output and subtitle mapping. No separate test-only filter.
    let limited = root.0.join("25p with subtitles.mp4");
    request.source = &interlaced;
    request.destination = &limited;
    request.codec = Codec::H264;
    request.limit_bytes = 1_048_576;
    request.frame_limit=budget::FrameLimit::Fps30;
    encode(&request,&mut detector,&cancel,|_|{}).unwrap();
    let limited_info=media::probe(&ffprobe,&limited,&cancel).unwrap();
    let v=&limited_info.streams[0];
    assert_eq!(v.raw["field_order"],"progressive");
    let r=v.avg_rate.unwrap();
    assert!((r.numerator as f64/r.denominator as f64-25.0).abs()<1.0);
    assert_eq!(limited_info.streams[1].codec.as_deref(),Some("mov_text"));
    fs::remove_file(&limited).unwrap();
    request.frame_limit=budget::FrameLimit::Original;
    let progressive = root.0.join("50p with subtitles.mp4");
    request.source = &interlaced;
    request.destination = &progressive;
    request.codec = Codec::H264;
    request.limit_bytes = 1_048_576;
    encode(&request, &mut detector, &cancel, |event| {
        assert!(!matches!(event, Event::Preflight { .. }));
    })
    .unwrap();
    let converted = media::probe(&ffprobe, &progressive, &cancel).unwrap();
    assert_eq!(converted.streams[0].raw["field_order"], "progressive");
    assert_eq!(converted.streams[0].avg_rate.unwrap().numerator, 50);
    assert_eq!(converted.streams[0].avg_rate.unwrap().denominator, 1);
    assert_eq!(converted.streams[1].codec.as_deref(), Some("mov_text"));

    let high=root.0.join("60 fps.mkv");
    let reduced=root.0.join("24 fps.mp4");
    run_fixture(&ffmpeg,&["-hide_banner","-v","error","-f","lavfi","-i",
        "testsrc2=size=320x180:rate=60:duration=2","-c:v","ffv1"],&high);
    request.source=&high;
    request.destination=&reduced;
    request.frame_limit=budget::FrameLimit::Fps24;
    let high_info=media::probe(&ffprobe,&high,&cancel).unwrap();
    let plan=budget::plan_with_fps(&high_info,request.limit_bytes,request.codec,
        request.max_long_edge,true,request.frame_limit).unwrap();
    assert!(!variable_frame_limit(&plan));
    assert!(cuda_video_filter(&plan,false).starts_with("fps=24/1,scale_cuda="));
    encode(&request,&mut detector,&cancel,|_|{}).unwrap();
    let info=media::probe(&ffprobe,&reduced,&cancel).unwrap();
    let v=&info.streams[0];
    assert_eq!(v.avg_rate,Some(crate::media::Rational{numerator:24,denominator:1}));
    assert_eq!(v.raw["nb_frames"].as_str(),Some("48"));
    assert!(info.duration_us.unwrap().abs_diff(2_000_000)<=50_000);
    fs::remove_file(&high).unwrap();
    fs::remove_file(&reduced).unwrap();
    request.source=&interlaced;
    request.destination=&progressive;
    request.frame_limit=budget::FrameLimit::Original;

    #[cfg(target_os = "linux")]
    {
        let full = Request::new(&ffmpeg).args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-xerror",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25:duration=1",
            "-c:v",
            "libx264",
            "-f",
            "mp4",
            "/dev/full",
        ]);
        assert!(matches!(
            run_encoder(&full, "libx264", &cancel),
            Err(Error::DiskFull)
        ));
    }
    #[cfg(windows)]
    if let Some(full_root) = std::env::var_os("DOTORCA_TEST_FULL_ROOT") {
        use std::io::Write;

        let full_root = PathBuf::from(full_root);
        let output = full_root.join("disk-full.mp4");
        let filler = full_root.join("fixture-filler.bin");
        request.source = &source;
        request.destination = &output;
        request.codec = Codec::H264;
        let before = fs::read(&source).unwrap();
        let mut attempts = 0;
        let result = encode(&request, &mut detector, &cancel, |event| {
            if matches!(event, Event::Encoding { .. }) {
                attempts += 1;
                let mut file = File::options()
                    .write(true)
                    .create_new(true)
                    .open(&filler)
                    .unwrap();
                let block = vec![0; 1024 * 1024];
                for size in [block.len(), 4096] {
                    loop {
                        match file.write_all(&block[..size]) {
                            Ok(()) => {}
                            Err(error) if error.kind() == io::ErrorKind::StorageFull => break,
                            Err(error) => panic!("unexpected fixture write failure: {error}"),
                        }
                        assert!(
                            file.metadata().unwrap().len() <= 32 * 1024 * 1024,
                            "fixture must be run on a dedicated 32 MiB test volume"
                        );
                    }
                }
            }
        });
        assert!(matches!(result, Err(Error::DiskFull)), "{result:?}");
        assert_eq!(attempts, 1, "disk exhaustion must not trigger fallback");
        assert_eq!(fs::read(&source).unwrap(), before);
        assert!(!output.exists());
        fs::remove_file(&filler).unwrap();
        assert_eq!(fs::read_dir(&full_root).unwrap().count(), 0);
    }
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 10);
}

#[test]
fn nvenc_quality_requires_positive_caps(){
    let has=|a:&[&str],key:&str,value:&str|a.windows(2).any(|w|w==[key,value]);
    let unknown=nvenc_quality(None,NvencProfile::default());
    assert!(has(&unknown,"-bf","0"));
    assert!(!unknown.contains(&"-b_ref_mode")&&!unknown.contains(&"-rc-lookahead")&&!unknown.contains(&"-temporal-aq"));
    let t600=nvenc_quality(Some(NvencCaps{max_b_frames:0,middle_ref:false,lookahead:true,temporal_aq:true,ten_bit:true}),NvencProfile::default());
    assert!(has(&t600,"-bf","0")&&has(&t600,"-rc-lookahead","16")&&has(&t600,"-temporal-aq","1"));
    assert!(!t600.contains(&"-b_ref_mode"));
    let full=nvenc_quality(Some(NvencCaps{max_b_frames:4,middle_ref:true,lookahead:true,temporal_aq:true,ten_bit:true}),NvencProfile::default());
    assert!(has(&full,"-bf","3")&&has(&full,"-b_ref_mode","middle")&&has(&full,"-temporal-aq","1"));
}

#[test]
fn nvenc_codec_profiles_and_vbr_cap_reach_real_command(){
    let info=media::parse("input.mp4".into(),br#"{"format":{"duration":"30","size":"100000000"},"streams":[{"codec_type":"video","width":1920,"height":1080,"pix_fmt":"yuv420p","avg_frame_rate":"30000/1001","time_base":"1/90000"}]}"#).unwrap();
    let source=Path::new("input.mp4");let destination=Path::new("output.mp4");
    let mut policy=CompressionPolicy::default();
    policy.nvenc.0[0]=NvencProfile{multipass:2,b_frames:3,b_reference:1,lookahead:2,spatial_aq:12,temporal_aq:1,limit_enabled:1,limit_mbps:1};
    policy.nvenc.0[1]=NvencProfile{multipass:1,spatial_aq:0,..NvencProfile::default()};
    let caps=Some(NvencCaps{max_b_frames:4,middle_ref:true,lookahead:true,temporal_aq:true,ten_bit:true});
    for codec in [Codec::Av1,Codec::Hevc,Codec::H264] {
        let plan=budget::plan(&info,100_000_000,codec,1920).unwrap();
        let request=EncodeRequest{source,destination,ffmpeg:Path::new("ffmpeg"),ffprobe:Path::new("ffprobe"),limit_bytes:plan.limit_bytes,codec,max_long_edge:1920,frame_limit:budget::FrameLimit::Original,policy,timeout:Duration::from_secs(30)};
        let rate=initial_bitrate(&plan,Route::Nvenc,policy);
        let cmd=encode_command(&request,&info,&plan,timeline::Clock::from_stream(plan.source).unwrap(),false,Route::Nvenc,caps,Some(true),false,rate,destination);
        let arg=|key:&str|cmd.args.windows(2).find(|p|p[0].to_str()==Some(key)).map(|p|p[1].to_string_lossy().into_owned());
        assert_eq!(arg("-split_encode_mode:v:0"),None);
        let sfe=encode_command(&request,&info,&plan,timeline::Clock::from_stream(plan.source).unwrap(),false,Route::Nvenc,caps,Some(true),true,rate,destination);
        assert_eq!(sfe.args.windows(2).any(|p|p[0]=="-split_encode_mode:v:0"&&p[1]=="2"),codec!=Codec::H264);
        let qsv=encode_command(&request,&info,&plan,timeline::Clock::from_stream(plan.source).unwrap(),false,Route::Qsv,None,None,true,rate,destination);
        assert!(!qsv.args.iter().any(|p|p=="-split_encode_mode:v:0"));
        assert_eq!(arg("-rc").as_deref(),Some("vbr"));
        match codec{
            Codec::Av1=>{
                assert_eq!(rate,1_000_000);
                assert_eq!(arg("-b:v").as_deref(),Some("1000000"));
                assert_eq!(arg("-maxrate:v").as_deref(),Some("1000000"));
                assert_eq!(arg("-multipass").as_deref(),Some("fullres"));
                assert_eq!(arg("-bf").as_deref(),Some("2"));
                assert_eq!(arg("-b_ref_mode").as_deref(),Some("disabled"));
                assert_eq!(arg("-rc-lookahead").as_deref(),Some("8"));
                assert_eq!(arg("-aq-strength").as_deref(),Some("12"));
                assert_eq!(arg("-temporal-aq").as_deref(),Some("0"));
            }
            Codec::Hevc=>{assert_eq!(arg("-multipass").as_deref(),Some("disabled"));assert_eq!(arg("-spatial-aq").as_deref(),Some("0"));assert!(rate>1_000_000);}
            Codec::H264=>{assert_eq!(arg("-multipass").as_deref(),Some("qres"));assert_eq!(arg("-bf").as_deref(),Some("3"));assert!(rate>1_000_000);}
        }
    }
    let plan=budget::archive_plan(&info,1920,budget::FrameLimit::Original).unwrap();
    assert_eq!(initial_bitrate(&plan,Route::Nvenc,policy),plan.video_bps.min(1_000_000));
}

#[test]
fn hardware_initial_rate_reserves_video_budget_only() {
    let mut info=media::parse("fixture.mp4".into(),br#"{"format":{"duration":"30"},"streams":[{"codec_type":"video","width":1920,"height":1080,"pix_fmt":"yuv420p","avg_frame_rate":"30000/1001"},{"codec_type":"audio","channels":2}]}"#).unwrap();
    for duration in [30_000_000,600_000_000,600_000_001,3_600_000_000] {
        info.duration_us=Some(duration);
        let plan=budget::plan(&info,100_000_000,Codec::Hevc,1280).unwrap();
        let percent=95;
        for route in [Route::Nvenc,Route::Qsv,Route::Amf] {
            assert_eq!(initial_bitrate(&plan,route,CompressionPolicy::default()),(u128::from(plan.video_bps)*percent/100) as u64);
        }
        assert_eq!(initial_bitrate(&plan,Route::Software,CompressionPolicy::default()),plan.video_bps);
        assert_eq!(plan.video_bytes+plan.audio_bytes+plan.mux_reserve_bytes,plan.limit_bytes);
    }
}

#[test]
fn nvenc_command_keeps_video_frames_on_cuda_for_all_output_depths() {
    let mut info=media::parse("input.mp4".into(),br#"{"format":{"duration":"30"},"streams":[{"codec_type":"video","width":1920,"height":1080,"pix_fmt":"yuv420p","avg_frame_rate":"30000/1001","time_base":"1/90000"}]}"#).unwrap();
    let source=Path::new("input.mp4");
    let destination=Path::new("output.mp4");
    for depth in [8,10] {
        info.streams[0].bit_depth=Some(depth);
        for codec in [Codec::H264,Codec::Hevc,Codec::Av1] {
            for interlaced in [false,true] {
                let plan=budget::plan(&info,100_000_000,codec,1280).unwrap();
                let request=EncodeRequest{source,destination,ffmpeg:Path::new("ffmpeg"),ffprobe:Path::new("ffprobe"),limit_bytes:plan.limit_bytes,codec,max_long_edge:1280,frame_limit:budget::FrameLimit::Original,policy:CompressionPolicy::strict(),timeout:Duration::from_secs(30)};
                let clock=timeline::Clock::from_stream(plan.source).unwrap();
                let cmd=encode_command(&request,&info,&plan,clock,interlaced,Route::Nvenc,None,Some(true),false,plan.video_bps,destination);
                let arg=|key:&str|cmd.args.windows(2).find(|pair|pair[0].to_str()==Some(key)).map(|pair|pair[1].to_string_lossy().into_owned()).unwrap();
                assert_eq!(arg("-hwaccel"),"cuda");
                assert_eq!(arg("-hwaccel_output_format"),"cuda");
                assert_eq!(arg("-extra_hw_frames"),"8");
                assert_eq!(arg("-threads:v"),"1");
                assert!(cmd.args.iter().position(|x|x=="-extra_hw_frames")<cmd.args.iter().position(|x|x=="-i"));
                assert_eq!(arg("-pix_fmt"),"+cuda");
                assert_eq!(arg("-maxrate:v"),percent_rate(plan.video_bps,120).to_string());
                assert_eq!(arg("-bufsize:v"),percent_rate(plan.video_bps,200).to_string());
                let custom=EncodeRequest{policy:CompressionPolicy{video_budget_percent:90,peak_percent:105,vbv_percent:150,allow_bpp_downscale:false,..request.policy},..request};
                let rate=initial_bitrate(&plan,Route::Nvenc,custom.policy);
                assert_eq!(rate,percent_rate(plan.video_bps,90));
                let custom_cmd=encode_command(&custom,&info,&plan,clock,interlaced,Route::Nvenc,None,Some(true),false,rate,destination);
                let custom_arg=|key:&str|custom_cmd.args.windows(2).find(|pair|pair[0].to_str()==Some(key)).map(|pair|pair[1].to_string_lossy().into_owned()).unwrap();
                assert_eq!(custom_arg("-maxrate:v"),percent_rate(rate,105).to_string());
                assert_eq!(custom_arg("-bufsize:v"),percent_rate(rate,150).to_string());
                let vf=arg("-vf");
                let mut limited_plan=budget::plan(&info,100_000_000,codec,1280).unwrap();
                limited_plan.drop_rate=Some(crate::media::Rational{numerator:30,denominator:1});
                let limited_vf=cuda_video_filter(&limited_plan,interlaced);
                if variable_frame_limit(&limited_plan) {
                    assert!(limited_vf.contains("settb=expr=1/30,select="));
                    assert!(limited_vf.contains("setpts=PTS:strip_fps=1"));
                } else {
                    assert!(limited_vf.contains("fps=30/1,"));
                }
                let cadence=if variable_frame_limit(&limited_plan){"settb="}else{"fps="};
                assert!(limited_vf.find(cadence).unwrap()<limited_vf.find("scale_cuda=").unwrap());
                assert!(!limited_vf.contains("hwdownload")&&!limited_vf.contains("hwupload"));
                if interlaced{assert!(limited_vf.starts_with("bwdif_cuda="));}
                assert_eq!(vf,format!("{},{}",cuda_video_filter(&plan,interlaced),monotonic_pts_filter(1,clock.den)));
                assert!(vf.contains("scale_cuda=1280:720:interp_algo=lanczos"));
                assert_eq!(vf.starts_with("bwdif_cuda=mode=send_field:"),interlaced);
                assert!(vf.contains(if plan.output_depth()==Some(10){":format=p010le:"}else{":format=nv12:"}));
                assert!(!vf.contains("hwdownload")&&!vf.contains("hwupload")&&!vf.contains("bwdif=")&&!vf.contains("scale="));
                for support in [Some(false),None] {
                    let hybrid=encode_command(&custom,&info,&plan,clock,interlaced,Route::Nvenc,None,support,false,rate,destination);
                    let arg=|key:&str|hybrid.args.windows(2).find(|pair|pair[0].to_str()==Some(key)).map(|pair|pair[1].to_string_lossy().into_owned());
                    assert_eq!(arg("-c:v").as_deref(),Some(Route::Nvenc.encoder(codec)));
                    assert_eq!(arg("-pix_fmt").as_deref(),Some("+cuda"));
                    if support==Some(false) {
                        assert_eq!(arg("-hwaccel").as_deref(),Some("none"));
                        assert!(arg("-hwaccel_output_format").is_none());
                        assert!(arg("-extra_hw_frames").is_none());
                        assert!(arg("-threads:v").is_none());
                        assert_eq!(arg("-vf").unwrap(),format!("hwupload_cuda=device=0,{vf}"));
                    } else {
                        assert_eq!(arg("-hwaccel").as_deref(),Some("cuda"));
                        assert_eq!(arg("-hwaccel_device").as_deref(),Some("0"));
                        assert_eq!(arg("-extra_hw_frames").as_deref(),Some("8"));
                        assert_eq!(arg("-threads:v").as_deref(),Some("1"));
                        assert_eq!(arg("-vf").unwrap(),vf);
                    }
                }
            }
        }
    }
}

#[test]
fn eta_uses_measured_media_time_and_does_not_guess_during_warmup(){
    assert_eq!(pass_eta(7_200_000_000,1_800_000_000,Duration::from_secs(180)),Some(540));
    assert_eq!(pass_eta(60_000_000,20_000_000,Duration::from_secs(3)),Some(6));
    assert_eq!(pass_eta(60_000_000,59_900_000,Duration::from_secs(10)),Some(1));
    assert_eq!(pass_eta(60_000_000,20_000_000,Duration::from_secs(2)),None);
    assert_eq!(pass_eta(60_000_000,0,Duration::from_secs(10)),None);
    assert_eq!(pass_eta(60_000_000,60_000_000,Duration::from_secs(10)),None);
    assert_eq!(pass_eta(60_000_000,61_000_000,Duration::from_secs(10)),None);
    assert_eq!(pass_eta(0,1,Duration::from_secs(10)),None);
    let mut samples=std::cell::RefCell::new(Vec::new());
    read_progress(&b"out_time_us=N/A\nout_time_us=-1\nout_time_us=10000\nout_time_us=20000\nout_time_us=10000\nout_time_us=1000000\n"[..],100_000_000,&|p,_,eta|samples.borrow_mut().push((p,eta)));
    assert_eq!(*samples.get_mut(),vec![(0,None),(0,None),(1,None)]);
}
#[test]
fn encoder_exit_and_diagnostic_classification_is_fail_closed(){
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    let cancel=AtomicBool::new(false);
    let outcome=|code:u32,diagnostic:&str,discarded:u64,stop:Stop|process::Outcome{
        stop,
        #[cfg(unix)]
        status:std::process::ExitStatus::from_raw((code as i32)<<8),
        #[cfg(windows)]
        status:std::process::ExitStatus::from_raw(code),
        stdout:process::Capture{bytes:vec![],discarded:0},
        stderr:process::Capture{bytes:diagnostic.as_bytes().to_vec(),discarded},
    };
    assert!(finish_encoder(Ok(outcome(0,"",0,Stop::Exited)),"test",&cancel).unwrap().is_none());
    let diag="[h264] Invalid NAL unit size (0 > 20905).";
    assert_eq!(finish_encoder(Ok(outcome(0,diag,0,Stop::Exited)),"test",&cancel).unwrap().as_deref(),Some(diag));
    assert!(finish_encoder(Ok(outcome(0,"",99,Stop::Exited)),"test",&cancel).unwrap().unwrap().contains("99 bytes omitted"));
    assert!(matches!(finish_encoder(Ok(outcome(1,diag,0,Stop::Exited)),"test",&cancel),Err(Error::Process(_))));
    assert!(matches!(finish_encoder(Ok(outcome(1,diag,99,Stop::Exited)),"test",&cancel),Err(Error::Process(s)) if s.contains("99 bytes omitted")&&s.contains("test:")));
    assert!(matches!(finish_encoder(Ok(outcome(0,"No space left on device",0,Stop::Exited)),"test",&cancel),Err(Error::DiskFull)));
    assert!(matches!(finish_encoder(Ok(outcome(0,"",0,Stop::TimedOut)),"test",&cancel),Err(Error::Process(_))));
    cancel.store(true,Ordering::Release);
    assert!(matches!(finish_encoder(Ok(outcome(0,"",0,Stop::Exited)),"test",&cancel),Err(Error::Cancelled)));
}
#[test]
fn warning_destination_is_distinct_and_keeps_extension(){
    assert_eq!(warning_destination(Path::new("source.MP4")).unwrap(),PathBuf::from("source_WARN.MP4"));
    assert_eq!(warning_destination(Path::new("source_ARCHIVE_AV1_1920.MP4")).unwrap(),PathBuf::from("source_ARCHIVE_AV1_1920_WARN.MP4"));
}
#[test]
fn archive_av1_keeps_b_frames_timestamps_and_strict_errors(){
    let info=media::parse("input.mp4".into(),br#"{"format":{"duration":"30","size":"100000000"},"streams":[{"codec_type":"video","width":1920,"height":1080,"pix_fmt":"yuv420p","avg_frame_rate":"30000/1001","r_frame_rate":"30000/1001","time_base":"1/90000"}]}"#).unwrap();
    let mut plan=budget::archive_plan(&info,1920,budget::FrameLimit::Original).unwrap();
    let caps=Some(NvencCaps{max_b_frames:4,middle_ref:true,lookahead:true,temporal_aq:true,ten_bit:true});
    let source=Path::new("input.mp4");let destination=Path::new("output.mp4");
    let request=EncodeRequest{source,destination,ffmpeg:Path::new("ffmpeg"),ffprobe:Path::new("ffprobe"),limit_bytes:plan.limit_bytes,codec:Codec::Av1,max_long_edge:1920,frame_limit:budget::FrameLimit::Original,policy:CompressionPolicy::strict(),timeout:Duration::from_secs(30)};
    let clock=timeline::Clock::from_stream(plan.source).unwrap();
    for archive in [true,false]{
        plan.archive=archive;
        let cmd=encode_command(&request,&info,&plan,clock,false,Route::Nvenc,caps,Some(true),false,plan.video_bps,destination);
        let arg=|key:&str|cmd.args.windows(2).find(|pair|pair[0].to_str()==Some(key)).map(|pair|pair[1].to_string_lossy().into_owned());
        assert_eq!(arg("-bf").as_deref(),Some("3"));
        assert_eq!(arg("-b_ref_mode").as_deref(),Some("middle"));
        assert_eq!(arg("-rc-lookahead").as_deref(),Some("16"));
        assert_eq!(arg("-temporal-aq").as_deref(),Some("1"));
        assert_eq!(arg("-fps_mode:v").as_deref(),Some("passthrough"));
        assert!(cmd.args.iter().any(|a|a=="-copyts"));
        assert!(cmd.args.iter().any(|a|a=="-xerror"));
        let tolerant=EncodeRequest{policy:CompressionPolicy::default(),..request};
        let cmd2=encode_command(&tolerant,&info,&plan,clock,false,Route::Nvenc,caps,Some(true),false,plan.video_bps,destination);
        assert!(!cmd2.args.iter().any(|a|a=="-xerror"));
        assert!(cmd2.args.windows(2).any(|p|p[0]=="-loglevel"&&p[1]=="warning"));
        assert!(!arg("-vf").unwrap().contains("fps="));
        assert!(arg("-vf").unwrap().ends_with(&monotonic_pts_filter(1,90000)));
    }
}
#[test]
fn duration_retry_exception_is_strictly_above_limit_and_first_pass_only() {
    let limit=1_000_000;
    let longer=600_000_001;
    assert_eq!(DEFAULT_RETRY_LIMIT_MINUTES,10);
    assert!(!accept_oversize(600_000_000,10,0,limit+1,limit));
    assert!(accept_oversize(longer,10,0,limit+1,limit));
    assert!(!accept_oversize(longer,10,0,limit,limit));
    assert!(!accept_oversize(longer,10,0,0,limit));
    assert!(!accept_oversize(longer,10,1,limit+1,limit));
    assert!(!accept_oversize(u64::MAX,0,0,limit+1,limit));
    assert!(!accept_oversize(longer,120,0,limit+1,limit));
    assert!(accept_oversize(u64::MAX,u32::MAX,0,limit+1,limit));
}

#[test]
fn archive_container_and_stage_retention(){
    assert_eq!(crate::archive::extension(Path::new("a.mkv"),Some("matroska,webm")),"MKV");
    assert_eq!(crate::archive::extension(Path::new("a.MP4"),Some("mov,mp4,m4a,3gp,3g2,mj2")),"MP4");
    assert_eq!(crate::archive::extension(Path::new("a.mp4"),Some("matroska,webm")),"MKV");
    let root=test_root();let mut stage=Stage::create(&root.0).unwrap();
    let candidate=stage.0.join("encoded.mkv");fs::write(&candidate,b"candidate").unwrap();stage.1=true;drop(stage);
    assert_eq!(fs::read(candidate).unwrap(),b"candidate");
}
