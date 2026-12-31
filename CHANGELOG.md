# Changelog

Versions follow [semantic versioning](https://semver.org).

## 1.0.0

First version. Speaks the protocol of ZeroMQ in plain Rust, over a stream of yours, without libzmq.

### Connect

- Open a connection from either side with `shake_hands`, over any stream that reads and writes, in ZMTP 3.1 or 3.0.
- Give your socket a name with `shake_hands_as`, and know who called with `Peer`: its version, its socket type, its identity.
- Say which type of socket you are, any of those of ZMTP 3.1, with `SocketType`, and ask which ones it `talks_to`.
- Shake hands yourself, in an `async` program: `greeting`, `parse_greeting`, `ready_command`, `check_peer_ready`.

### Receive

- Read whole messages with `FrameReader::next_message`, each part in a `Vec` of its own.
- Read a message where it was received, without a copy: `next_message_in_place` gives a `Message`.
- Keep a message in one piece of memory, or give it to another thread: `next_message_to_keep` gives an `OwnedMessage`.
- Take the parts of a message by number, one after the other, or as an array of the size you expect: `part`, `parts`, `as_array`.
- Read frame by frame with `next_frame`, to see subscriptions and other commands.
- Go on after a timeout, even in the middle of a message: a read that fails loses nothing that `FrameReader` received.
- Limit how long a call may wait, whatever the peer says meanwhile, with `set_longest_wait`.
- Decode a frame from bytes that you received yourself with `decode_frame`: `None` when its end is still to come.

### Send

- Write a message of one part or more with `encode_message`, and a single frame with `write_frame`.
- Send a large body from where it is, after its `frame_header`.
- Send through the reader with `FrameReader::send`: what a timeout kept from leaving goes first.

### Subscribe and publish

- Ask a publisher for the messages that start with a prefix, or stop, with `Subscription`, in the form that its version reads.
- Read what a subscriber asks for with `Subscription::parse`, to publish to it.

### Heartbeats

- Answer the heartbeats of a peer while you wait: `next_message_answering_pings`, and the same in place or to keep.
- Ask a silent peer whether it is there with `Ping::new` or `Ping::with_time_to_live`, and look at `received_bytes`.
- Answer a heartbeat yourself with `Ping::parse` and `pong`, when you read frame by frame.

### Limits

- Choose the largest part you accept: a larger one is refused before it is read. A message has 64 parts at most, `MOST_MESSAGE_PARTS`.
- Learn why bytes are refused from `ZmtpError`, or that the stream failed from `ReadFrameError`.
- On Windows, a `TcpStream` that goes on after a timeout may lose bytes: give the reader a `TimedTcpStream`, or close at the first one.
- Only the NULL mechanism is spoken: nothing is encrypted, and PLAIN and CURVE are not there.
- It opens no socket, starts no thread and keeps no queue: calling again, turns and routing between several peers are yours to do.
- Rust 1.89 or later, on Linux, macOS and Windows, without `unsafe` code.
