//! `crf.c` and `crf_context.c`: the linear-chain CRF of the address parser, for prediction only.

use super::bin::{Cursor, Sparse, dense};
use super::trie::Trie;

const SIGNATURE: u32 = 0xCFCF_CFCF;

pub struct Crf {
    pub classes: Vec<String>,
    state_features: Trie,
    weights: Sparse,
    state_trans_features: Trie,
    state_trans_weights: Sparse,
    /// L × L: the score of the transition from label i to label j.
    trans: Vec<f64>,
}

impl Crf {
    pub fn read(c: &mut Cursor) -> std::io::Result<Self> {
        c.signature(SIGNATURE, "crf signature")?;
        let n = c.u32()? as usize;
        let len = c.u64()? as usize;
        let classes: Vec<String> = c.bytes(len)?.split(|&b| b == 0).take(n).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        let state_features = Trie::read(c)?;
        let weights = Sparse::read(c)?;
        let state_trans_features = Trie::read(c)?;
        let state_trans_weights = Sparse::read(c)?;
        let (m, k, trans) = dense(c)?;
        if classes.len() != n || m != n || k != n {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "libpostal model: crf classes"));
        }
        Ok(Crf { classes, state_features, weights, state_trans_features, state_trans_weights, trans })
    }

    /// `crf_tagger_predict`: the best label of each token. `features[t]` gives the state features and the
    /// features of the previous tag of token `t`.
    pub fn predict<F: AsRef<[u8]>>(&self, features: &[(Vec<F>, Vec<F>)]) -> Vec<usize> {
        let l = self.classes.len();
        let t_n = features.len();
        if t_n == 0 {
            return Vec::new();
        }
        let mut state = vec![0.0; t_n * l];
        let mut state_trans = vec![0.0; t_n * l * l];
        for (t, (fs, prev)) in features.iter().enumerate() {
            let row = &mut state[t * l..(t + 1) * l];
            for f in fs {
                if let Some(id) = self.state_features.data(f.as_ref()) {
                    for (class, w) in self.weights.row(id) {
                        row[class as usize] += w;
                    }
                }
            }
            let row = &mut state_trans[t * l * l..(t + 1) * l * l];
            for f in prev {
                if let Some(id) = self.state_trans_features.data(f.as_ref()) {
                    for (class, w) in self.state_trans_weights.row(id) {
                        row[class as usize] += w;
                    }
                }
            }
        }
        viterbi(&state, &state_trans, &self.trans, l)
    }
}

/// `crf_context_viterbi`: the path of maximum score. The first maximum wins a tie.
fn viterbi(state: &[f64], state_trans: &[f64], trans: &[f64], l: usize) -> Vec<usize> {
    let t_n = state.len() / l;
    let mut alpha = state[..l].to_vec();
    let mut back = vec![0usize; t_n * l];
    for t in 1..t_n {
        let mut cur = vec![0.0; l];
        for j in 0..l {
            let (mut max, mut arg) = (-f64::MAX, None);
            for i in 0..l {
                let s = alpha[i] + state_trans[t * l * l + i * l + j] + trans[i * l + j];
                if max < s {
                    max = s;
                    arg = Some(i);
                }
            }
            if let Some(i) = arg {
                back[t * l + j] = i;
            }
            cur[j] = max + state[t * l + j];
        }
        alpha = cur;
    }
    let mut labels = vec![0usize; t_n];
    let mut max = -f64::MAX;
    for (i, &a) in alpha.iter().enumerate() {
        if a > max {
            max = a;
            labels[t_n - 1] = i;
        }
    }
    for t in (0..t_n - 1).rev() {
        labels[t] = back[(t + 1) * l + labels[t + 1]];
    }
    labels
}

#[cfg(test)]
mod tests {
    #[test]
    fn viterbi_takes_the_transitions() {
        // Two labels: state scores favour 0 then 0, but the transition 0 -> 0 is very bad.
        let state = [1.0, 0.0, 1.0, 0.5];
        let st = [0.0; 8];
        let trans = [-5.0, 0.0, 0.0, 0.0];
        assert_eq!(super::viterbi(&state, &st, &trans, 2), vec![0, 1]);
        assert_eq!(super::viterbi(&state, &st, &[0.0; 4], 2), vec![0, 0]);
    }
}
