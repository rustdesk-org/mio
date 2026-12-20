#![cfg(all(windows, feature = "os-poll", feature = "os-ext"))]

use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::windows::io::FromRawHandle;
use std::time::{Duration, Instant};

use mio::event::Event;
use mio::windows::NamedPipe;
use mio::{Events, Interest, Poll, Token};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_READMODE_MESSAGE, PIPE_TYPE_MESSAGE,
};

const PIPE_SIZE: u32 = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

fn message_pipe(name: &str) -> io::Result<NamedPipe> {
    let wide: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
    // The name is NUL-terminated and the server uses overlapped I/O.
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE,
            1,
            PIPE_SIZE,
            PIPE_SIZE,
            0,
            std::ptr::null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // Transfer the newly created handle to its only owner.
    Ok(unsafe { NamedPipe::from_raw_handle(handle as _) })
}

fn wait_for(poll: &mut Poll, ready: fn(&Event) -> bool) -> io::Result<()> {
    let mut events = Events::with_capacity(8);
    let start = Instant::now();
    loop {
        let remaining = TIMEOUT.checked_sub(start.elapsed()).expect("I/O timed out");
        poll.poll(&mut events, Some(remaining))?;
        if events.iter().any(ready) {
            return Ok(());
        }
    }
}

#[test]
fn read_message_larger_than_internal_buffer() -> io::Result<()> {
    const MESSAGE_SIZE: usize = 6 * 1024;
    for send_first in [false, true] {
        let name = format!(r"\\.\pipe\mio-message-{}", rand::random::<u64>());
        let mut server = message_pipe(&name)?;
        let mut client = OpenOptions::new().read(true).write(true).open(&name)?;
        let mut poll = Poll::new()?;
        let message: Vec<_> = (0..MESSAGE_SIZE).map(|i| i as u8).collect();
        if send_first {
            client.write_all(&message)?;
        }
        poll.registry()
            .register(&mut server, Token(0), Interest::READABLE)?;
        if !send_first {
            client.write_all(&message)?;
        }
        let mut data = [0; MESSAGE_SIZE];
        let mut offset = 0;
        while offset < data.len() {
            wait_for(&mut poll, Event::is_readable)?;
            let n = server.read(&mut data[offset..])?;
            assert_ne!(n, 0, "unexpected EOF");
            offset += n;
        }
        assert_eq!(data.as_slice(), message.as_slice());
    }
    Ok(())
}

#[test]
fn write_fails_after_submit() -> io::Result<()> {
    let name = format!(r"\\.\pipe\mio-write-{}", rand::random::<u64>());
    let mut server = NamedPipe::new(&name)?;
    let client = OpenOptions::new().read(true).write(true).open(name)?;
    let mut poll = Poll::new()?;
    poll.registry()
        .register(&mut server, Token(0), Interest::WRITABLE)?;

    wait_for(&mut poll, Event::is_writable)?;
    // Keep the write pending by exceeding the pipe quota without reading.
    let data = vec![0; 2 * PIPE_SIZE as usize];
    assert_eq!(server.write(&data)?, data.len());
    drop(client);
    wait_for(&mut poll, Event::is_writable)?;
    let err = server.write(&data).unwrap_err();
    assert_ne!(err.kind(), io::ErrorKind::WouldBlock);
    Ok(())
}
