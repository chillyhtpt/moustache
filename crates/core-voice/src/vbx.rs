//! VBx (VB-HMM) with an identity PLDA: a refinement pass over an initial
//! speaker clustering.
//!
//! Reference: F. Landini, J. Profant, M. Diez, L. Burget, "Bayesian HMM
//! clustering of x-vector sequences (VBx) in speaker diarization: theory,
//! implementation and analysis on standard tasks", Computer Speech & Language,
//! 2022. The update equations follow the authors' reference implementation
//! (`VBx.py`, function `VBx`).
//!
//! # What "identity PLDA" means here
//!
//! The published VBx recipe projects x-vectors with an LDA + PLDA model that was
//! trained for the x-vector extractor. There is no published PLDA for the CAM++
//! (`3dspeaker_speech_campplus_sv_en_voxceleb_16k`) model, so this module uses
//! the simplest model that fits the VBx equations:
//!
//! - Within-speaker covariance is isotropic (`sigma_w^2 * I`). The embeddings are
//!   centred, length-normalised and divided by `sigma_w`, so after this step the
//!   within-speaker covariance is the identity.
//! - Between-speaker covariance is isotropic (`phi * I`). `phi` is estimated from
//!   the initial clustering (or set with [`VbxParams::phi`]) and clamped to
//!   `[phi_min, phi_max]`.
//!
//! Both variances are estimated from the meeting itself, from the initial labels.
//!
//! # Limits
//!
//! - An isotropic model cannot weight the more speaker-discriminative dimensions
//!   like a trained PLDA does. Expect a smaller gain than the paper reports.
//! - VBx only refines. It can merge speakers (their prior drops below
//!   `min_speaker_prior`) and move windows between speakers. It never creates a
//!   speaker that is not in the initial assignment.
//! - Cost is `O(iters * T * S * (D + S))`. That is fine for one meeting
//!   (a few thousand windows, fewer than 20 speakers).

/// Parameters of the VB-HMM. Defaults follow the VBx paper settings for
/// x-vectors extracted every 0.25 s from 1.5 s windows (`Fa = 0.3`, `Fb = 17`,
/// `loopP = 0.99`, initial smoothing `7.0`).
#[derive(Debug, Clone, PartialEq)]
pub struct VbxParams {
    /// Acoustic scaling factor (compensates for overlapping windows).
    pub fa: f64,
    /// Speaker regularisation factor.
    pub fb: f64,
    /// HMM self-loop probability (probability to stay with the same speaker).
    pub loop_prob: f64,
    /// Softmax temperature to turn the hard initial labels into soft responsibilities.
    pub init_smoothing: f64,
    /// Maximum number of VB iterations.
    pub max_iters: usize,
    /// Stop when the ELBO improves by less than this value.
    pub epsilon: f64,
    /// Speakers whose prior falls below this value are pruned.
    pub min_speaker_prior: f64,
    /// Between-speaker variance (in units of the within-speaker variance).
    /// `None` estimates it from the initial clustering.
    pub phi: Option<f64>,
    /// Lower clamp for the estimated `phi`.
    pub phi_min: f64,
    /// Upper clamp for the estimated `phi`.
    pub phi_max: f64,
}

impl Default for VbxParams {
    fn default() -> Self {
        Self {
            fa: 0.3,
            fb: 17.0,
            loop_prob: 0.99,
            init_smoothing: 7.0,
            max_iters: 40,
            epsilon: 1e-4,
            min_speaker_prior: 1e-3,
            phi: None,
            phi_min: 0.05,
            phi_max: 100.0,
        }
    }
}

const LOG_EPS: f64 = 1e-8;

/// Refines an initial per-window speaker assignment with VBx (VB-HMM) and an
/// identity PLDA (see the module documentation).
///
/// - `embeddings`: one embedding per window, in time order (for example 1.5 s
///   windows with a 0.75 s hop). L2-normalised input is expected; the function
///   normalises again to be safe.
/// - `initial`: the initial speaker label of each window (for example from the
///   sherpa-onnx clustering).
///
/// Returns one label per window. The labels are a subset of the initial label
/// values, so they map back to the initial speaker ids. If the input is empty,
/// has a length mismatch, inconsistent dimensions or only one speaker, the
/// function returns `initial` unchanged.
pub fn vbx_refine(embeddings: &[Vec<f32>], initial: &[usize], params: &VbxParams) -> Vec<usize> {
    let t_len = embeddings.len();
    if t_len == 0 || t_len != initial.len() {
        return initial.to_vec();
    }
    let dim = embeddings[0].len();
    if dim == 0 || embeddings.iter().any(|e| e.len() != dim) {
        return initial.to_vec();
    }
    let num_spk = initial.iter().copied().max().unwrap_or(0) + 1;
    let mut used = vec![false; num_spk];
    for &l in initial {
        used[l] = true;
    }
    let num_used = used.iter().filter(|u| **u).count();
    if num_used < 2 {
        return initial.to_vec();
    }

    let Some((x, phi)) = prepare_features(embeddings, initial, num_spk, params) else {
        return initial.to_vec();
    };
    let d = dim as f64;
    let sqrt_phi = phi.sqrt();
    // rho = X * V with V = sqrt(Phi) (isotropic).
    let rho: Vec<Vec<f64>> = x
        .iter()
        .map(|row| row.iter().map(|v| v * sqrt_phi).collect())
        .collect();
    // G_t = -0.5 * (||x_t||^2 + D * ln(2 pi)).
    let g: Vec<f64> = x
        .iter()
        .map(|row| {
            -0.5 * (row.iter().map(|v| v * v).sum::<f64>() + d * (2.0 * std::f64::consts::PI).ln())
        })
        .collect();

    // Soft initial responsibilities: softmax(init_smoothing * one_hot).
    let mut gamma = vec![vec![0.0f64; num_spk]; t_len];
    for (t, &l) in initial.iter().enumerate() {
        let mut row = vec![0.0f64; num_spk];
        row[l] = params.init_smoothing;
        softmax_in_place(&mut row);
        gamma[t] = row;
    }
    let mut pi: Vec<f64> = used
        .iter()
        .map(|u| if *u { 1.0 / num_used as f64 } else { 0.0 })
        .collect();

    let fa = params.fa;
    let fb = params.fb;
    let loop_p = params.loop_prob.clamp(0.0, 1.0);
    let mut prev_elbo: Option<f64> = None;

    for _ in 0..params.max_iters.max(1) {
        // Speaker model update.
        let mut inv_l = vec![0.0f64; num_spk];
        let mut a = vec![vec![0.0f64; dim]; num_spk];
        for s in 0..num_spk {
            let n_s: f64 = gamma.iter().map(|row| row[s]).sum();
            inv_l[s] = 1.0 / (1.0 + fa / fb * n_s * phi);
            let scale = inv_l[s] * fa / fb;
            for (t, row) in rho.iter().enumerate() {
                let w = gamma[t][s];
                if w == 0.0 {
                    continue;
                }
                for (acc, v) in a[s].iter_mut().zip(row) {
                    *acc += w * v;
                }
            }
            for v in &mut a[s] {
                *v *= scale;
            }
        }

        // Per-window log-likelihood under each speaker model.
        let a_sq: Vec<f64> = a.iter().map(|v| v.iter().map(|x| x * x).sum()).collect();
        let log_p: Vec<Vec<f64>> = rho
            .iter()
            .zip(&g)
            .map(|(row, g_t)| {
                (0..num_spk)
                    .map(|s| {
                        let dot: f64 = row.iter().zip(&a[s]).map(|(r, av)| r * av).sum();
                        fa * (dot - 0.5 * phi * (d * inv_l[s] + a_sq[s]) + g_t)
                    })
                    .collect()
            })
            .collect();

        // HMM forward-backward with tr = loopP * I + (1 - loopP) * pi.
        let fb_out = forward_backward(&log_p, &pi, loop_p);
        gamma = fb_out.gamma;

        let elbo = fb_out.log_px
            + fb * 0.5
                * (0..num_spk)
                    .map(|s| d * (inv_l[s].ln() - inv_l[s] + 1.0) - a_sq[s])
                    .sum::<f64>();

        // Speaker prior update.
        let mut new_pi = gamma[0].clone();
        for t in 1..t_len {
            let lse_prev = log_sum_exp(&fb_out.log_fw[t - 1]);
            for s in 0..num_spk {
                if pi[s] <= 0.0 {
                    continue;
                }
                let v = (lse_prev + log_p[t][s] + fb_out.log_bw[t][s] - fb_out.log_px).exp();
                new_pi[s] += (1.0 - loop_p) * pi[s] * v;
            }
        }
        // Prune speakers whose prior is too small, then renormalise.
        let total: f64 = new_pi.iter().sum();
        if total > 0.0 && total.is_finite() {
            for v in &mut new_pi {
                *v /= total;
            }
        }
        for v in &mut new_pi {
            if v.is_nan() || *v < params.min_speaker_prior {
                *v = 0.0;
            }
        }
        let total: f64 = new_pi.iter().sum();
        if total <= 0.0 || !total.is_finite() {
            break;
        }
        for v in &mut new_pi {
            *v /= total;
        }
        pi = new_pi;

        if let Some(prev) = prev_elbo
            && elbo - prev < params.epsilon
        {
            break;
        }
        prev_elbo = Some(elbo);
    }

    gamma
        .iter()
        .zip(initial)
        .map(|(row, &fallback)| {
            let mut best: Option<(usize, f64)> = None;
            for (s, &p) in row.iter().enumerate() {
                if pi[s] <= 0.0 || !p.is_finite() {
                    continue;
                }
                if best.is_none_or(|(_, bp)| p > bp) {
                    best = Some((s, p));
                }
            }
            best.map_or(fallback, |(s, _)| s)
        })
        .collect()
}

/// Centres, length-normalises and whitens the embeddings with the pooled
/// within-speaker variance. Returns the features and the between-speaker
/// variance `phi` (in within-speaker units).
fn prepare_features(
    embeddings: &[Vec<f32>],
    initial: &[usize],
    num_spk: usize,
    params: &VbxParams,
) -> Option<(Vec<Vec<f64>>, f64)> {
    let dim = embeddings[0].len();
    let t_len = embeddings.len();
    let d = dim as f64;

    let mut x: Vec<Vec<f64>> = embeddings
        .iter()
        .map(|e| l2_normalized(e.iter().map(|v| f64::from(*v)).collect()))
        .collect();
    let mut mean = vec![0.0f64; dim];
    for row in &x {
        for (m, v) in mean.iter_mut().zip(row) {
            *m += v;
        }
    }
    for m in &mut mean {
        *m /= t_len as f64;
    }
    // Centre and length-normalise to norm sqrt(D) (as in the VBx recipe).
    for row in &mut x {
        for (v, m) in row.iter_mut().zip(&mean) {
            *v -= m;
        }
        let normed = l2_normalized(std::mem::take(row));
        *row = normed.into_iter().map(|v| v * d.sqrt()).collect();
    }

    // Class means from the initial labels.
    let mut sums = vec![vec![0.0f64; dim]; num_spk];
    let mut counts = vec![0usize; num_spk];
    for (row, &l) in x.iter().zip(initial) {
        counts[l] += 1;
        for (acc, v) in sums[l].iter_mut().zip(row) {
            *acc += v;
        }
    }
    for (s, c) in counts.iter().enumerate() {
        if *c > 0 {
            for v in &mut sums[s] {
                *v /= *c as f64;
            }
        }
    }
    // Pooled within-speaker variance per dimension.
    let mut within = 0.0f64;
    for (row, &l) in x.iter().zip(initial) {
        within += row
            .iter()
            .zip(&sums[l])
            .map(|(v, m)| (v - m) * (v - m))
            .sum::<f64>();
    }
    let sigma_w2 = within / (t_len as f64 * d);
    if sigma_w2.is_nan() || sigma_w2 <= 1e-12 || !sigma_w2.is_finite() {
        return None;
    }
    let inv_sigma = 1.0 / sigma_w2.sqrt();
    for row in &mut x {
        for v in row.iter_mut() {
            *v *= inv_sigma;
        }
    }

    let phi = match params.phi {
        Some(p) if p.is_finite() && p > 0.0 => p,
        _ => {
            // Isotropic between-speaker variance: mean over used speakers of
            // ||m_s||^2 / D (the features are centred), in within-speaker units.
            let used: Vec<usize> = (0..num_spk).filter(|s| counts[*s] > 0).collect();
            let between = used
                .iter()
                .map(|s| sums[*s].iter().map(|v| v * v).sum::<f64>() / d)
                .sum::<f64>()
                / used.len().max(1) as f64;
            (between / sigma_w2).clamp(params.phi_min, params.phi_max)
        }
    };
    Some((x, phi))
}

struct ForwardBackward {
    gamma: Vec<Vec<f64>>,
    log_px: f64,
    log_fw: Vec<Vec<f64>>,
    log_bw: Vec<Vec<f64>>,
}

fn forward_backward(lls: &[Vec<f64>], pi: &[f64], loop_p: f64) -> ForwardBackward {
    let t_len = lls.len();
    let s_len = pi.len();
    // log tr[i][j] = log(loopP * [i == j] + (1 - loopP) * pi[j] + eps)
    let ltr: Vec<Vec<f64>> = (0..s_len)
        .map(|i| {
            (0..s_len)
                .map(|j| {
                    let stay = if i == j { loop_p } else { 0.0 };
                    (stay + (1.0 - loop_p) * pi[j] + LOG_EPS).ln()
                })
                .collect()
        })
        .collect();
    let mut log_fw = vec![vec![f64::NEG_INFINITY; s_len]; t_len];
    let mut log_bw = vec![vec![f64::NEG_INFINITY; s_len]; t_len];
    for s in 0..s_len {
        log_fw[0][s] = lls[0][s] + (pi[s] + LOG_EPS).ln();
    }
    let mut tmp = vec![0.0f64; s_len];
    for t in 1..t_len {
        for j in 0..s_len {
            for i in 0..s_len {
                tmp[i] = log_fw[t - 1][i] + ltr[i][j];
            }
            log_fw[t][j] = lls[t][j] + log_sum_exp(&tmp);
        }
    }
    log_bw[t_len - 1].fill(0.0);
    for t in (0..t_len - 1).rev() {
        for i in 0..s_len {
            for j in 0..s_len {
                tmp[j] = ltr[i][j] + lls[t + 1][j] + log_bw[t + 1][j];
            }
            log_bw[t][i] = log_sum_exp(&tmp);
        }
    }
    let log_px = log_sum_exp(&log_fw[t_len - 1]);
    let gamma = (0..t_len)
        .map(|t| {
            (0..s_len)
                .map(|s| (log_fw[t][s] + log_bw[t][s] - log_px).exp())
                .collect()
        })
        .collect();
    ForwardBackward {
        gamma,
        log_px,
        log_fw,
        log_bw,
    }
}

fn log_sum_exp(v: &[f64]) -> f64 {
    let max = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !max.is_finite() {
        return max;
    }
    max + v.iter().map(|x| (x - max).exp()).sum::<f64>().ln()
}

fn softmax_in_place(v: &mut [f64]) {
    let lse = log_sum_exp(v);
    for x in v.iter_mut() {
        *x = (*x - lse).exp();
    }
}

fn l2_normalized(mut v: Vec<f64>) -> Vec<f64> {
    let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm > 0.0 {
        for x in &mut v {
            *x /= norm;
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small deterministic xorshift RNG with Box-Muller Gaussian samples.
    struct Rng(u64);
    impl Rng {
        fn uniform(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        }
        fn gauss(&mut self) -> f64 {
            let u1 = self.uniform();
            let u2 = self.uniform();
            (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
        }
    }

    fn unit(v: Vec<f64>) -> Vec<f32> {
        l2_normalized(v).into_iter().map(|x| x as f32).collect()
    }

    fn center(rng: &mut Rng, dim: usize) -> Vec<f64> {
        l2_normalized((0..dim).map(|_| rng.gauss()).collect())
    }

    fn sample(rng: &mut Rng, c: &[f64], noise: f64) -> Vec<f32> {
        unit(c.iter().map(|v| v + noise * rng.gauss()).collect())
    }

    #[test]
    fn fixes_noisy_initial_labels_for_two_speakers() {
        for seed in [0x9E37_79B9_7F4A_7C15u64, 1, 2, 3, 99, 2026] {
            let dim = 64;
            let mut rng = Rng(seed);
            let ca = center(&mut rng, dim);
            let cb = center(&mut rng, dim);
            let mut truth = Vec::new();
            for block in 0..4 {
                truth.extend(std::iter::repeat_n(block % 2, 20));
            }
            let embeddings: Vec<Vec<f32>> = truth
                .iter()
                .map(|&l| sample(&mut rng, if l == 0 { &ca } else { &cb }, 0.12))
                .collect();
            let mut initial = truth.clone();
            for idx in [3usize, 11, 27, 44, 58, 71] {
                initial[idx] = 1 - initial[idx];
            }
            assert_ne!(initial, truth);

            let refined = vbx_refine(&embeddings, &initial, &VbxParams::default());
            assert_eq!(refined, truth, "seed {seed}");
        }
    }

    #[test]
    fn single_speaker_stays_one_speaker() {
        let dim = 64;
        let mut rng = Rng(42);
        let ca = center(&mut rng, dim);
        let embeddings: Vec<Vec<f32>> = (0..60).map(|_| sample(&mut rng, &ca, 0.12)).collect();

        let initial = vec![0usize; 60];
        let refined = vbx_refine(&embeddings, &initial, &VbxParams::default());
        assert_eq!(refined, initial);
    }

    #[test]
    fn over_split_single_speaker_merges_into_one() {
        for seed in [1234u64, 5, 6, 7, 8, 77] {
            let dim = 64;
            let mut rng = Rng(seed);
            let ca = center(&mut rng, dim);
            let embeddings: Vec<Vec<f32>> = (0..60).map(|_| sample(&mut rng, &ca, 0.12)).collect();
            // Clustering wrongly split one speaker into two alternating blocks.
            let initial: Vec<usize> = (0..60).map(|i| (i / 10) % 2).collect();
            let refined = vbx_refine(&embeddings, &initial, &VbxParams::default());
            let first = refined[0];
            assert!(
                refined.iter().all(|l| *l == first),
                "seed {seed}: {refined:?}"
            );
        }
    }

    #[test]
    fn keeps_initial_label_ids() {
        // Labels 2 and 5 (sparse ids) must map back to the same ids.
        let dim = 32;
        let mut rng = Rng(7);
        let ca = center(&mut rng, dim);
        let cb = center(&mut rng, dim);
        let truth: Vec<usize> = (0..40).map(|i| if i < 20 { 2 } else { 5 }).collect();
        let embeddings: Vec<Vec<f32>> = truth
            .iter()
            .map(|&l| sample(&mut rng, if l == 2 { &ca } else { &cb }, 0.1))
            .collect();
        let mut initial = truth.clone();
        initial[5] = 5;
        let refined = vbx_refine(&embeddings, &initial, &VbxParams::default());
        assert_eq!(refined, truth);
    }

    #[test]
    fn degenerate_inputs_return_initial() {
        let p = VbxParams::default();
        assert!(vbx_refine(&[], &[], &p).is_empty());
        let e = vec![vec![1.0f32, 0.0], vec![0.0, 1.0]];
        assert_eq!(vbx_refine(&e, &[0], &p), vec![0]);
        let bad = vec![vec![1.0f32, 0.0], vec![1.0]];
        assert_eq!(vbx_refine(&bad, &[0, 1], &p), vec![0, 1]);
    }
}
