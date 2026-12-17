//! Channels, TCP connections and DNS lookups (AD6, AD13).
use super::*;

pub(super) fn channel_create(out: u64) -> Result<i64, i64> {
    let k = state();
    writable(k, out, 16)?;
    let p = cur(k);
    if p.handles.free() < 2 {
        return Err(E_LIMIT);
    }
    let pid = p.pid;
    let c = k.chans.create(pid)?;
    // Two slots are free, so both inserts succeed.
    let p = cur(k);
    let s = p.handles.insert(chan_end(c, handle::SEND)).unwrap_or(0);
    let r = p.handles.insert(chan_end(c, handle::RECV)).unwrap_or(0);
    copy_out(out, &words(&[s, r]))?;
    Ok(0)
}

/// `tcp_connect(ip, port, out)` (AD13): opens the TCP connection to the IPv4 address in the
/// low 32 bits of `ip` (big-endian) and writes a send handle and a receive handle (two `u64`)
/// that the kernel relays to it. Unconfined processes may connect, as they may make every
/// other call (AD16). `E_RIGHTS` for a confined process without `LAUNCH_NET`,
/// `E_IO` without a network, `E_LIMIT` while there is no lease yet, the one connection is in
/// use or in TIME-WAIT, or the caller lacks two handles or channels; `E_INVAL` for port 0 or
/// an address the stack refuses.
pub(super) fn tcp_connect(ip: u64, port: u64, out: u64) -> Result<i64, i64> {
    let k = state();
    if cur(k).confine.as_ref().is_some_and(|c| !c.net) {
        return Err(E_RIGHTS);
    }
    let (Ok(ip), Ok(port)) = (u32::try_from(ip), u16::try_from(port)) else {
        return Err(E_INVAL);
    };
    writable(k, out, 16)?;
    if !crate::net::ENABLED {
        return Err(E_IO);
    }
    if k.relay.is_some() || cur(k).handles.free() < 2 {
        return Err(E_LIMIT);
    }
    let r = crate::net::with_stack(|s, _| s.connect((ip.to_be_bytes(), port)));
    match r {
        None | Some(Err(klib::net::Error::State | klib::net::Error::NoAddress)) => {
            return Err(E_LIMIT);
        }
        Some(Err(_)) => return Err(E_INVAL),
        Some(Ok(())) => {}
    }
    let pid = cur(k).pid;
    let made = k
        .chans
        .create(pid)
        .and_then(|up| match k.chans.create(pid) {
            Ok(down) => Ok((up, down)),
            Err(e) => {
                k.chans.close(up, true);
                k.chans.close(up, false);
                Err(e)
            }
        });
    let Ok((up, down)) = made else {
        crate::net::with_stack(|s, now| s.abort(now));
        return made.map(|_| 0);
    };
    // Two slots are free, so both inserts succeed.
    let p = cur(k);
    let s = p.handles.insert(chan_end(up, handle::SEND)).unwrap_or(0);
    let r = p.handles.insert(chan_end(down, handle::RECV)).unwrap_or(0);
    k.relay = Some(klib::net::Relay::new(up, down));
    copy_out(out, &words(&[s, r]))?;
    Ok(0)
}

/// `dns_resolve(name, len, out)` (AD13, #54): asks the lease's DNS server for the IPv4
/// addresses of the `len`-byte name, waits for the answer (at most 7 s, docs/AD13-IP-Stack.md)
/// and writes up to `DNS_MAX` big-endian addresses, four bytes each, to `out`; returns their
/// count. The same rights as `tcp_connect`. `E_INVAL` for a name the stack cannot ask,
/// `E_LIMIT` before the lease or while another process's query runs, `E_NOENT` when the name
/// has no A record, `E_IO` without a network, on a timeout, a truncated answer or a lost lease.
pub(super) fn dns_resolve(ptr: u64, len: u64, out: u64) -> Result<i64, i64> {
    let k = state();
    if cur(k).confine.as_ref().is_some_and(|c| !c.net) {
        return Err(E_RIGHTS);
    }
    // A name of at most 255 bytes on the wire has at most 253 bytes of text, or 254 with a
    // final dot. A kernel array: nothing owned may live across the waits below (I61).
    let mut buf = [0u8; 254];
    let n = usize::try_from(len).map_err(|_| E_INVAL)?;
    let name = buf.get_mut(..n).filter(|b| !b.is_empty()).ok_or(E_INVAL)?;
    copy_in(ptr, name)?;
    writable(k, out, (DNS_MAX * 4) as u64)?;
    if !crate::net::ENABLED {
        return Err(E_IO);
    }
    let pid = cur(k).pid;
    // An owner cancelled while it waited left its query behind: drop it.
    let busy = |k: &Kernel, o: u32| {
        k.procs
            .iter()
            .flatten()
            .any(|p| p.pid == o && p.state != State::Ended)
    };
    match k.dns {
        Some(o) if busy(k, o) => return Err(E_LIMIT),
        Some(_) => {
            crate::net::with_stack(|s, _| s.cancel_resolve());
            k.dns = None;
        }
        None => {}
    }
    match crate::net::with_stack(|s, now| s.resolve(name, now)) {
        None | Some(Err(klib::net::Error::State | klib::net::Error::NoAddress)) => {
            return Err(E_LIMIT);
        }
        Some(Err(_)) => return Err(E_INVAL),
        Some(Ok(())) => {}
    }
    k.dns = Some(pid);
    let r = loop {
        match crate::net::with_stack(|s, _| s.resolved()) {
            Some(None) => leave(State::Runnable), // the scheduler pumps the NIC meanwhile
            r => break r,
        }
    };
    state().dns = None;
    match r {
        Some(Some(Ok(ips))) => {
            let n = ips.len().min(DNS_MAX);
            copy_out(out, &ips[..n].concat())?;
            Ok(n as i64)
        }
        Some(Some(Err(klib::net::Error::NotFound))) => Err(E_NOENT),
        _ => Err(E_IO),
    }
}

pub(super) fn chan_end(c: u32, right: u8) -> Entry {
    Entry {
        kind: Kind::Channel,
        rights: right,
        obj: c,
    }
}

pub(super) fn channel_send(h: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    let c = cur(state())
        .handles
        .get(h, Kind::Channel, handle::SEND)?
        .obj;
    uaccess::check(ptr, len)?;
    let len = usize::try_from(len).map_err(|_| E_LIMIT)?;
    while !state().chans.reserve(c, len)? {
        block(Wait::Send(c));
    }
    let mut buf = alloc::vec![0u8; len];
    if let Err(e) = copy_in(ptr, &mut buf) {
        state().chans.release(c, len);
        return Err(e);
    }
    state().chans.commit(c, len, buf);
    Ok(0)
}

pub(super) fn channel_recv(h: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    let c = cur(state())
        .handles
        .get(h, Kind::Channel, handle::RECV)?
        .obj;
    uaccess::check(ptr, cap)?;
    let len = loop {
        match state().chans.peek(c)? {
            Some(n) => break n,
            None => block(Wait::Recv(c)),
        }
    };
    if len as u64 > cap {
        return Err(E_LIMIT); // the message stays queued
    }
    let k = state();
    writable(k, ptr, len as u64)?;
    let m = k.chans.pop(c);
    copy_out(ptr, &m)?;
    Ok(len as i64)
}
