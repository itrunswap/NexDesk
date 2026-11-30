// Synthetic source for this benchmark branch. The viewer and session codec
// use the production pipeline. Nothing here reads an operating-system screen.
pub(super) fn run_chart(
    control: std::path::PathBuf, source: FrameSink, stop: &AtomicBool,
    settings: &CaptureSettings, shared: &Counters,
) {
    let full = FrameSize { width: 3840, height: 2160 };
    let mut converter = crate::desktop_capture::DesktopPixels::default();
    let mut data = Vec::<u8>::new();
    let mut width = 0;
    let mut phase = 0u32;
    let mut motion = false;
    let mut last_check = Instant::now() - Duration::from_secs(1);
    run_capture_loop(stop, &settings.fps, || {
        let started = Instant::now();
        let size = settings.output_size(full);
        if size.width != width {
            width = size.width;
            let stride = width as usize * 4;
            let period = 256usize;
            let mut tile = vec![0u8; period * stride];
            for y in 0..period {
                for x in 0..width as usize {
                    let cell = x / 10;
                    let row = y / 16;
                    let seed = (cell as u32).wrapping_mul(0x45d9f3b) ^
                        (row as u32).wrapping_mul(0x99c07);
                    let ink = x%10 > 1 && x%10 < 8 && y%16 > 2 && y%16 < 13 &&
                        (seed.rotate_left((y%16) as u32) >> (x%10) & 1 != 0);
                    let rgb = if ink {
                        [[204,210,222],[71,182,218],[149,198,115]][(cell/9+row)%3]
                    } else { [30,32,36] };
                    let i = y*stride+x*4;
                    tile[i..i+4].copy_from_slice(&[rgb[2],rgb[1],rgb[0],255]);
                }
            }
            data.resize(stride*(size.height as usize+period),0);
            for (i,line) in data.chunks_exact_mut(stride).enumerate() {
                let t=(i%period)*stride; line.copy_from_slice(&tile[t..t+stride]);
            }
        }
        if last_check.elapsed() >= Duration::from_millis(300) {
            motion=std::fs::read_to_string(&control).is_ok_and(|s| s=="scroll");
            last_check=Instant::now();
        }
        if motion { phase = (phase+5)%256; }
        let stride=width*4;
        let offset=(phase*stride) as usize;
        let end=offset+(size.height*stride) as usize;
        let detail=settings.text_detail.load(Relaxed);
        if let Some(frame)=converter.frame(&data[offset..end],stride,size,detail) {
            let prepared=Instant::now();
            let accepted=source.submit(&frame);
            record_frame(shared,accepted,CaptureFrame {
                region:None,text_detail:Some(detail),size,
                preparation:prepared-started,submission:prepared.elapsed()
            });
        }
    });
}
