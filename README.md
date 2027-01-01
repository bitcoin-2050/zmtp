# bitcoin2050-zmtp

[![tests](https://github.com/bitcoin-2050/zmtp/actions/workflows/tests.yml/badge.svg?branch=main)](https://github.com/bitcoin-2050/zmtp/actions/workflows/tests.yml) [![crates.io](https://img.shields.io/crates/v/bitcoin2050-zmtp)](https://crates.io/crates/bitcoin2050-zmtp) [![docs.rs](https://img.shields.io/docsrs/bitcoin2050-zmtp)](https://docs.rs/bitcoin2050-zmtp) [![license](https://img.shields.io/badge/license-Apache--2.0-blue)](https://github.com/bitcoin-2050/zmtp/blob/main/LICENSE)

![bitcoin2050-zmtp hears over ZeroMQ what a Bitcoin node announces, and your program knows each new block at once.](https://bitcoin2050.org/pictures/zmtp/cover.svg)

ZeroMQ is how many programs tell others that something just happened. This crate hears them, and tells them, in plain Rust and without libzmq: a Bitcoin node uses ZeroMQ to announce each new block, so your program knows at once.

```sh
cargo add bitcoin2050-zmtp
```

You need a node that runs with `-zmqpubhashblock=tcp://127.0.0.1:28332`; [without a node](#share-work-and-know-who-calls), two ends in one program. Paste this in `src/main.rs`, then `cargo run --release`:

```rust,no_run
use std::io::Write;
use std::net::TcpStream;

use bitcoin2050_zmtp::{FrameReader, SocketType, Subscription, shake_hands};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut stream = TcpStream::connect("127.0.0.1:28332")?;
    let node = shake_hands(&mut stream, SocketType::Sub)?;
    let new_blocks = Subscription::Subscribe(b"hashblock".to_vec());
    stream.write_all(&new_blocks.encode(node.version))?;

    let mut reader = FrameReader::new(stream, 1024); // no part above 1,024 bytes
    while let Some(message) = reader.next_message_answering_pings()? {
        let [_topic, hash, _counter] = message.as_slice() else { continue };
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        println!("new block {hash}");
    }
    println!("the node has stopped");
    Ok(())
}
```

A line comes with each block, and the last one when the node stops:

```text
new block 568205a94448468d808f1e844224e8ba571a76c0231af0e62ef995ace3a29fd6
new block 2996aad878e0871e19981969d91ab2b4f8a09ed6074189eff2426b95fa35bbda
the node has stopped
```

| You want to | Look at |
| --- | --- |
| hear of transactions too, or of whole blocks | [several topics](#hear-several-topics) |
| know that a message was lost | [the counter](#know-that-you-missed-something) |
| do something else between two messages | [a longest wait](#do-something-else-while-you-wait) |
| notice that the node is frozen | [a question](#know-that-the-node-is-still-there) |
| send messages of your own | [publish](#publish-your-own-messages) |
| ask a question and get the answer | [ask and answer](#ask-and-answer) |
| give work to several programs | [share work](#share-work-and-know-who-calls) |
| read messages that come without a pause | [without a copy](#read-many-messages) |
| use it in an `async` program | [your own sockets](#with-async) |

**Want a whole program?** The [cookbook](https://bitcoin2050.org/cookbook/zmtp/) has whole programs made with this crate, to run as they are and to take in your project: [recipes](#recipes).

You bring the connection, it does the talking: no C library, no runtime, no other crate.

| | **This crate** | `zeromq` | |
| --- | ---: | ---: | ---: |
| Read 1,000 messages of 32 bytes, in place | **22 µs** | 74 µs | 3.3× faster |
| The same, to keep them | **51 µs** | 78 µs | 1.5× faster |
| Read 1,000 messages of 1 KiB, in place | **41 µs** | 105 µs | 2.5× faster |
| The same, to keep them | **79 µs** | 103 µs | 1.3× faster |
| Read 10 messages of 1 MiB, in place | **148 µs** | 211 µs | 1.4× faster |
| The same, to keep them | **163 µs** | 214 µs | 1.3× faster |

Both read the same bytes from memory, and look at each part once. Through a connection, large messages take the time of the connection first: with parts of 256 KiB, the two are as fast. Messages of three parts, read with `next_message_in_place` and `next_message_to_keep`, [below](#read-many-messages). `next_message` gives a `Vec` for each part, and takes more: 87 µs for the first line. One thread of a 64-bit ARM processor, `zeromq` 0.7.0. Measure it again: `cargo bench`. Built with `lto = "fat"` and `codegen-units = 1`: put both in the `[profile.release]` of your program to get these times.

<!-- x86-64 -->
The same on an x86-64 processor:

| | **This crate** | `zeromq` | |
| --- | ---: | ---: | ---: |
| Read 1,000 messages of 32 bytes, in place | **34.9 µs** | 115 µs | 3.3× faster |
| The same, to keep them | **77.5 µs** | 117 µs | 1.5× faster |
| Read 1,000 messages of 1 KiB, in place | **54.4 µs** | 223 µs | 4.1× faster |
| The same, to keep them | **130 µs** | 201 µs | 1.5× faster |
| Read 10 messages of 1 MiB, in place | **622 µs** | 1,453 µs | 2.3× faster |
| The same, to keep them | **642 µs** | 1,469 µs | 2.3× faster |

<!-- end of x86-64 -->

## Hear several topics

A node has five, each with its option: `hashblock`, `hashtx`, `rawblock`, `rawtx` and `sequence`. Start it with `-zmqpubhashblock=tcp://127.0.0.1:28332 -zmqpubhashtx=tcp://127.0.0.1:28332`, and ask for both on the same connection:

```rust,no_run
use std::io::Write;
use std::net::TcpStream;
use std::time::Duration;

use bitcoin2050_zmtp::{FrameReader, SocketType, Subscription, shake_hands};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut stream = TcpStream::connect("127.0.0.1:28332")?;
    // What listens on a wrong port may never answer: do not wait for ever.
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let node = shake_hands(&mut stream, SocketType::Sub)?;
    for topic in ["hashblock", "hashtx"] {
        let subscription = Subscription::Subscribe(topic.into());
        stream.write_all(&subscription.encode(node.version))?;
    }
    stream.set_read_timeout(None)?; // a block can take an hour

    // Parts of 1 KiB at most. For whole blocks, `rawblock`, take 4 MiB: `4 << 20`.
    // This waits as long as it takes: to do something else meanwhile, see below.
    let mut reader = FrameReader::new(stream, 1024);
    while let Some(message) = reader.next_message_answering_pings()? {
        let [topic, body, _counter] = message.as_slice() else { continue };
        let hash: String = body.iter().map(|byte| format!("{byte:02x}")).collect();
        println!("{} {hash}", String::from_utf8_lossy(topic));
    }
    println!("the node has stopped");
    Ok(())
}
```

```text
hashtx 24169347e26ae0e595b06c3223946c0578c977e34f8dd78cdf1fc54cdc29df2d
hashblock 609e540de2924e018a9a9c9f15b1a882eeb494a3344c830d093098391456226e
the node has stopped
```

A node announces a transaction twice, when it arrives and when a block takes it.

## Know that you missed something

![The counter goes from 8 to 11: two messages were lost.](https://bitcoin2050.org/pictures/zmtp/missed.svg)

ZeroMQ drops messages for a subscriber that reads too slowly, without a word. So a Bitcoin node ends each message with a counter, one for each topic, that goes up by one each time. ZeroMQ itself has none: a publisher of yours adds its own. This says how many messages were lost:

```rust
use std::collections::HashMap;

/// How many messages of this topic were lost since the last one.
fn lost(last: &mut HashMap<Vec<u8>, u32>, topic: &[u8], counter: &[u8]) -> Option<u32> {
    let counter = u32::from_le_bytes(counter.try_into().ok()?);
    let before = last.insert(topic.to_vec(), counter)?;
    Some(counter.wrapping_sub(before).wrapping_sub(1))
}

fn main() {
    let mut last = HashMap::new();
    assert_eq!(lost(&mut last, b"hashblock", &[7, 0, 0, 0]), None);
    assert_eq!(lost(&mut last, b"hashblock", &[8, 0, 0, 0]), Some(0));
    assert_eq!(lost(&mut last, b"hashblock", &[11, 0, 0, 0]), Some(2));
}
```

`None` is for the first message of a topic: unless it counts 0, others came before it, and nothing says whether they were sent before you called or lost since.

**What was lost after the last message, no counter shows**: it would take another message to tell. If a publisher of yours stops, let its last message hold how many it sent; if it goes on without end, let it send one now and then, even when it has nothing to say.

After a loss, ask the node for what you need by its RPC. Keep `last` when you connect again: the next counter then says what you missed meanwhile, as long as the node was not started again. It would count from 0, and nothing in a message says so: a number smaller than the last one gives a huge loss, and a larger one a loss that is too small, or none. So after each new connection, ask the node where it is, whatever the counter says.

## Read many messages

`next_message` gives each part in a `Vec` of its own. That takes a tenth of a microsecond per message: nothing beside a few blocks an hour, and most of the time when messages come without a pause. `next_message_to_keep` puts a message in one piece of memory, to keep it or to give it to another thread, and takes about half of that. `next_message_in_place` leaves it where it was received, and takes a quarter. Look at the parts, then ask for the next message:

```rust
use bitcoin2050_zmtp::{FrameReader, ReadFrameError, encode_message};

/// The sum of the measures that a publisher sent, each in a message of two parts: the name of a sensor, and a number.
fn sum(received: impl std::io::Read) -> Result<f64, ReadFrameError> {
    let mut reader = FrameReader::new(received, 1024);
    let mut sum = 0.0;
    while let Some(message) = reader.next_message_in_place()? {
        // As many names as you expect parts: a message with more, or fewer, is passed over.
        let Some([_sensor, value]) = message.as_array() else { continue };
        if let Ok(bytes) = value.try_into() {
            sum += f64::from_le_bytes(bytes);
        }
    }
    Ok(sum)
}

fn main() -> Result<(), ReadFrameError> {
    let sent = [20.5_f64, 21.0].map(|value| encode_message(&[b"kitchen", &value.to_le_bytes()]));
    assert_eq!(sum(sent.concat().as_slice())?, 41.5);
    Ok(())
}
```

On a connection, take `next_message_in_place_answering_pings`, or `next_message_to_keep_answering_pings`: they answer the heartbeats meanwhile.

## Do something else while you wait

Set two times: how long a read of the stream may last, for a node that says nothing, and how long a call may wait, for one that has no news and only says that it is there. `next_message` then gives an error when no message came. Nothing is lost: call it again, and it goes on where it stopped, even in the middle of a message.

This takes a `TimedTcpStream`, from [`bitcoin2050-timed-stream`](https://github.com/bitcoin-2050/timed-stream): `cargo add bitcoin2050-timed-stream`. On Windows, a `TcpStream` that is read again after a timeout loses bytes now and then.

```rust,no_run
use std::io::ErrorKind;
use std::time::Duration;

use bitcoin2050_timed_stream::TimedTcpStream;
use bitcoin2050_zmtp::{FrameReader, ReadFrameError};

/// `stream` comes from `shake_hands`, and has its subscriptions.
fn follow(mut stream: TimedTcpStream) -> Result<(), ReadFrameError> {
    let longest_wait = Some(Duration::from_secs(10));
    stream.set_read_timeout(longest_wait)?;
    let mut reader = FrameReader::new(stream, 1024);
    reader.set_longest_wait(longest_wait);
    loop {
        match reader.next_message_answering_pings() {
            Ok(Some(message)) => println!("{} parts", message.len()),
            Ok(None) => return Ok(()), // the node has stopped: connect again
            Err(ReadFrameError::Stream(error))
                if error.kind() == ErrorKind::TimedOut =>
            {
                println!("nothing new");
            }
            Err(error) => return Err(error),
        }
    }
}
```

## Know that the node is still there

![A node without news answers a question; one that is frozen gives an error.](https://bitcoin2050.org/pictures/zmtp/still-there.svg)

A node that is frozen, or behind a cable that was cut, does not close the connection: it looks like a node without news. Ask it. This gives an error when nothing came for two waits of the stream, the second one after a question:

```rust,no_run
use std::io::ErrorKind;

use bitcoin2050_timed_stream::TimedTcpStream;
use bitcoin2050_zmtp::{FrameReader, Ping, ReadFrameError};

/// The next message; `None` when the node has stopped. Set a read timeout on the stream first.
fn next_or_gone(
    reader: &mut FrameReader<TimedTcpStream>,
) -> Result<Option<Vec<Vec<u8>>>, ReadFrameError> {
    let mut heard_before_asking = None;
    loop {
        match reader.next_message_answering_pings() {
            Err(ReadFrameError::Stream(error))
                if error.kind() == ErrorKind::TimedOut =>
            {
                if heard_before_asking == Some(reader.received_bytes()) {
                    return Err(ReadFrameError::Stream(error)); // not a byte since the question
                }
                heard_before_asking = Some(reader.received_bytes());
                reader.send(&Ping::new().encode())?;
            }
            message_or_error => return message_or_error,
        }
    }
}
```

Write with `send`, and not to the stream itself, once a reader has it: when a timeout cut a frame, `send` starts with the rest of it, and what you write to the stream would land in its middle.

## Publish your own messages

Accept a connection, read what the subscriber asks for, and send it the messages that start that way:

```rust,no_run
use std::net::TcpListener;
use std::time::Duration;

use bitcoin2050_timed_stream::TimedTcpStream;
use bitcoin2050_zmtp::{FrameReader, SocketType, Subscription, encode_message, shake_hands};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:5556")?;
    let (stream, _address) = listener.accept()?;
    let mut stream = TimedTcpStream::new(stream);
    // One that no longer reads does not hold us for ever.
    stream.set_write_timeout(Some(Duration::from_secs(10)));
    shake_hands(&mut stream, SocketType::Pub)?;

    // The subscriber says which messages it wants, by how they start.
    let mut reader = FrameReader::new(stream, 1024);
    while let Some(frame) = reader.next_frame()? {
        if let Some(Subscription::Subscribe(prefix)) = Subscription::parse(frame.kind, frame.body)? {
            if b"weather".starts_with(&prefix) {
                let message = encode_message(&[b"weather", b"rain"]);
                reader.send(&message)?;
            }
        }
    }
    Ok(())
}
```

To send many messages in a row, put a `BufWriter` around the stream, and `flush` it when you have no more to say: one write for each short message takes six times longer.

For several subscribers, give a thread to each, and a write timeout to its stream, as here: one that no longer reads would hold the others. After a timeout, `send` the same message again, or close the connection. The recipe [publish](https://bitcoin2050.org/cookbook/zmtp/publish/) has it in full. A subscription is no message, and `next_message` does not give it: read frame by frame, as here.

## Keep the connection alive

Some peers check that you are still there, and leave if you do not answer: a publisher made with libzmq and `ZMQ_HEARTBEAT_IVL` does. `next_message_answering_pings` answers while it waits. If you read frame by frame, as the publisher above, answer them yourself:

```rust
use std::error::Error;
use std::io::Write;

use bitcoin2050_zmtp::{DecodedFrame, Ping};

fn answer(frame: DecodedFrame<'_>, stream: &mut impl Write) -> Result<(), Box<dyn Error>> {
    if let Some(ping) = Ping::parse(frame.kind, frame.body)? {
        stream.write_all(&ping.pong())?;
    }
    Ok(())
}
```

## Ask and answer

One side says that it is a `SocketType::Req`, the other a `SocketType::Rep`: one question, then its answer, then the next question. You keep that order, and you put an empty part first, in the question and in the answer: without it, libzmq throws the message away and says nothing.

```rust,no_run
use std::io::Write;
use std::net::TcpStream;

use bitcoin2050_zmtp::{FrameReader, SocketType, encode_message, shake_hands};

fn ask(address: &str, question: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut stream = TcpStream::connect(address)?;
    shake_hands(&mut stream, SocketType::Req)?;
    stream.write_all(&encode_message(&[b"", question]))?;
    let answer = FrameReader::new(stream, 1 << 20).next_message_answering_pings()?;
    match answer.as_deref() {
        Some([empty, answer]) if empty.is_empty() => Ok(answer.clone()),
        _ => Err("the other side left, or said something else".into()),
    }
}
```

## Share work, and know who calls

![A Push gives each job to the worker that it chooses, among those who Pull.](https://bitcoin2050.org/pictures/zmtp/share-work.svg)

A `Push` gives work to those who `Pull` it. The one who gives accepts the connections, and writes each job to the worker of its choice. Both ends are in this program, which needs nothing beside it:

```rust
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::thread;

use bitcoin2050_zmtp::{FrameReader, SocketType, encode_message, shake_hands, shake_hands_as};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let worker = thread::spawn(move || {
        let mut stream = TcpStream::connect(address).ok()?;
        shake_hands_as(&mut stream, SocketType::Pull, b"worker 7").ok()?;
        FrameReader::new(stream, 1024).next_message_answering_pings().ok()?
    });

    let (mut stream, _address) = listener.accept()?;
    let peer = shake_hands(&mut stream, SocketType::Push)?;
    println!("{} takes a job", peer.identity.escape_ascii());
    stream.write_all(&encode_message(&[b"print", b"label 12"]))?;

    assert_eq!(peer.identity, b"worker 7");
    assert_eq!(worker.join().ok().flatten(), Some(vec![b"print".to_vec(), b"label 12".to_vec()]));
    Ok(())
}
```

It prints:

```text
worker 7 takes a job
```

A `Push` gets no answer: a job that is on its way when the worker stops is lost. When none may be lost, ask with a `Req`.

`shake_hands_as` gives your socket a name, what libzmq calls its identity or its routing id, and `Peer::identity` is the name of the other. With a `Router`, that is how you know a client again when it comes back. Anybody can say any name: it is not a proof.

## With `async`

`shake_hands` and `FrameReader` wait on a stream. In a program of `tokio`, or with thousands of sockets, keep yours, and give this what you received, however it was cut. What follows touches no socket, and says what to send:

```rust
use bitcoin2050_zmtp::{
    FrameKind, GREETING_BYTES, MOST_MESSAGE_PARTS, MinorVersion, SocketType, Subscription, ZmtpError,
    check_peer_ready, decode_frame, encode_message, greeting, parse_greeting, ready_command,
};

const LARGEST_PART_BYTES: usize = 1 << 20;

/// What a subscriber waits for.
enum Step {
    Greeting,
    Ready(MinorVersion),
    Messages,
}

struct Subscriber {
    received: Vec<u8>,
    step: Step,
    parts: Vec<Vec<u8>>,
}

impl Subscriber {
    /// Gives the messages that are whole now, and adds to `to_send` what the publisher must hear.
    fn take(&mut self, bytes: &[u8], to_send: &mut Vec<u8>) -> Result<Vec<Vec<Vec<u8>>>, ZmtpError> {
        self.received.extend_from_slice(bytes);
        let mut messages = Vec::new();
        let mut done = 0; // how much of what was received is read
        loop {
            let left = &self.received[done..];
            if let Step::Greeting = self.step {
                let Some(theirs) = left.first_chunk::<GREETING_BYTES>() else { break };
                self.step = Step::Ready(parse_greeting(theirs)?);
                done += GREETING_BYTES;
                to_send.extend(ready_command(SocketType::Sub));
                continue;
            }
            // Its end is still to come.
            let Some(frame) = decode_frame(left, LARGEST_PART_BYTES)? else { break };
            match (&self.step, frame.kind) {
                (Step::Ready(version), FrameKind::Command) => {
                    check_peer_ready(frame.body, SocketType::Sub)?;
                    let everything = Subscription::Subscribe(Vec::new());
                    to_send.extend(everything.encode(*version));
                    self.step = Step::Messages;
                }
                (Step::Messages, FrameKind::MessagePart) => {
                    if self.parts.len() + 1 == MOST_MESSAGE_PARTS {
                        return Err(ZmtpError::TooManyParts); // or it would fill the memory
                    }
                    self.parts.push(frame.body.to_vec());
                }
                (Step::Messages, FrameKind::LastMessagePart) => {
                    self.parts.push(frame.body.to_vec());
                    messages.push(std::mem::take(&mut self.parts));
                }
                (Step::Messages, FrameKind::Command) => {} // a `Ping`, that `Ping::parse` reads
                _ => return Err(ZmtpError::UnexpectedCommand),
            }
            done += frame.encoded_bytes;
        }
        self.received.drain(..done); // once: after each frame, it would move all the others each time
        Ok(messages)
    }
}

fn main() {
    let mut subscriber = Subscriber { received: Vec::new(), step: Step::Greeting, parts: Vec::new() };
    let mut to_send = greeting().to_vec(); // send this as soon as the socket is open

    // What a publisher says, one byte at a time.
    let mut said = greeting().to_vec();
    said.extend(ready_command(SocketType::Pub));
    said.extend(encode_message(&[b"weather", b"rain"]));
    let mut heard = Vec::new();
    for byte in said {
        heard.extend(subscriber.take(&[byte], &mut to_send).unwrap());
    }
    assert_eq!(heard, [[b"weather".to_vec(), b"rain".to_vec()]]);
}
```

## When the other side misbehaves

You set the largest part you accept, and a message has 64 parts at most: with parts of 4 MiB, a stranger can make you hold 256 MiB. Anything above is refused before it is read:

```rust
use bitcoin2050_zmtp::{ZmtpError, decode_frame};

fn main() {
    // The start of a frame that announces 200 bytes.
    let error = decode_frame(&[0, 200], 100).unwrap_err();

    assert_eq!(error, ZmtpError::FrameTooLarge { size_bytes: 200, max_body_bytes: 100 });
    println!("{error}");
}
```

Set a timeout on the stream before you say hello. It is for each read: a stranger who gives one byte at a time can make a handshake last, so a server open to all also closes those that take too long. After a write of yours to the stream that timed out, close the connection: the other side may have half a message, and nothing after it could be read. `send` keeps the other half for the next call, as do the answers to heartbeats: only close when the other side reads nothing for too long.

To go on after a timeout, of a read or of a write, take the `TimedTcpStream` of [`bitcoin2050-timed-stream`](https://github.com/bitcoin-2050/timed-stream). Those of `TcpStream` are not enough on Windows. A read that ends with one may lose what came at that moment, and the next frame is nonsense. A write that ends with one may leave all the same: `send` would then send it twice. With such timeouts on a stream of your own, close the connection at the first one. A `TcpStream` without a timeout is fine.

## Recipes

Whole programs made with this crate, to run as they are and to take in your project: `cookbook play carry-news` shows the first one at work, once you have [the command](https://bitcoin2050.org/cookbook/#play-one).

| You want to | Take |
| --- | --- |
| listen from another machine | [carry-news](https://bitcoin2050.org/cookbook/zmtp/carry-news/) |
| bring every log to one place | [collect-logs](https://bitcoin2050.org/cookbook/zmtp/collect-logs/) |
| show every player where the others are | [game-server](https://bitcoin2050.org/cookbook/zmtp/game-server/) |
| show in a web page what your programs publish, as it happens | [live-page](https://bitcoin2050.org/cookbook/zmtp/live-page/) |
| keep the same prices in every shop | [price-table](https://bitcoin2050.org/cookbook/zmtp/price-table/) |
| tell every program of a machine what just happened | [publish](https://bitcoin2050.org/cookbook/zmtp/publish/) |
| bring the measures of many sensors to your screens | [sensor-hub](https://bitcoin2050.org/cookbook/zmtp/sensor-hub/) |
| share a night of work between your computers | [share-work](https://bitcoin2050.org/cookbook/zmtp/share-work/) |
| sell from two places, without selling twice | [stock-service](https://bitcoin2050.org/cookbook/zmtp/stock-service/) |
| hear of blocks and transactions, for days | [watch-node](https://bitcoin2050.org/cookbook/zmtp/watch-node/) |

[Every recipe](https://bitcoin2050.org/cookbook/all/) of the book, by trade or by a word.

## Check it yourself

`cargo test` takes a few seconds. The last line looks for bytes that break it, until you stop it: it needs the nightly compiler and `cargo-fuzz`.

```sh
git clone https://github.com/bitcoin-2050/zmtp && cd zmtp
cargo test
(cd fuzz && cargo +nightly fuzz run --fuzz-dir . peer_bytes)
```

- The greeting, the `READY` command, the subscriptions and the heartbeats, byte for byte as the specification writes them, in ZMTP 3.0 and 3.1.
- Every refusal with its exact error: a wrong signature, a version below 3, another mechanism, a socket type yours does not talk to, a frame above your limit.
- A stream cut, slow or interrupted anywhere: the read is taken up where it stopped, or ends in an error.
- Whole messages, whatever the pieces they come in: each part once, in order, whichever way you ask for them.
- Sizes made to lie: the memory taken follows the bytes received, a few times as many at most, never the size announced.

To read the code, start with `src/frame.rs`, then `src/handshake.rs`.

## Limits

It speaks the NULL mechanism of ZeroMQ, the one that Bitcoin nodes speak: nothing is encrypted, and PLAIN and CURVE are not there. Two programs of yours that others must not hear can take [`bitcoin2050-private-line`](https://github.com/bitcoin-2050/private-line). A code of yours on each message (HMAC) refuses one that was changed, and not one that somebody recorded and says again the next day: that takes a number, and a memory of the last one. libzmq calls again by itself when a connection ends, and keeps your messages in a queue: this crate does neither.

Rust 1.89 or later, on Linux, macOS and Windows.

## License

Copyright 2026 Mounir R'Quiba. Apache License 2.0: keep the LICENSE and NOTICE files if you reuse this code.

To report a bug or send a change, read [CONTRIBUTING.md](CONTRIBUTING.md) first. Part of [Bitcoin 2050](https://bitcoin2050.org).
