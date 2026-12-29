//! What client and servers agree on: a question of 64 bytes. If it begins with `d`, the answer is as many bytes as it says,
//! and then goodbye. Everything else is sent back as it is.

pub const QUESTION: usize = 64;

pub fn download(count: u64) -> [u8; QUESTION] {
    let mut question = [0; QUESTION];
    question[0] = b'd';
    question[1..9].copy_from_slice(&count.to_be_bytes());
    question
}

/// How many bytes somebody wants, if that's what the question is about.
pub fn wanted(question: &[u8]) -> Option<u64> {
    (question.first() == Some(&b'd')).then(|| u64::from_be_bytes(question[1..9].try_into().unwrap()))
}

/// Long enough to take any part of it from any place in the first `PERIOD`.
pub const PERIOD: usize = 251;
pub fn pattern() -> Vec<u8> {
    (0..PERIOD + (1 << 17)).map(|i| (i % PERIOD) as u8).collect()
}
