#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    use handwriting::capture::hid::{run_capture, CaptureEvent};

    println!("Move ONE finger on the trackpad. Ctrl+C to quit.\n");
    eprintln!("device: {:?}", handwriting::capture::device_status());
    run_capture(|ev| match ev {
        CaptureEvent::Info(info) => {
            println!("TouchpadInfo: max_x={}, max_y={}", info.max_x, info.max_y);
        }
        CaptureEvent::Frame(contacts) => {
            for c in &contacts {
                println!(
                    "id={:>2} x={:>6} y={:>6} tip={}",
                    c.id, c.x, c.y, c.tip
                );
            }
        }
    })
}

#[cfg(not(windows))]
fn main() {
    eprintln!("spike is Windows-only");
}
