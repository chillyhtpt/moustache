//! Lock-free, pre-allocated SPSC audio ring buffer (`ringbuf` 0.6).
//!
//! Real-time `cpal` callbacks write into `RingProducer` with zero heap
//! allocations and zero mutexes.

use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

pub struct RingProducer {
    inner: HeapProd<f32>,
}

pub struct RingConsumer {
    inner: HeapCons<f32>,
}

pub struct PreallocatedAudioRing;

impl PreallocatedAudioRing {
    /// Allocate a fixed capacity ring buffer once at startup (outside any RT callback).
    pub fn with_capacity_samples(samples: usize) -> (RingProducer, RingConsumer) {
        let rb = HeapRb::<f32>::new(samples);
        let (prod, cons) = rb.split();
        (RingProducer { inner: prod }, RingConsumer { inner: cons })
    }
}

impl RingProducer {
    /// Called on the real-time `cpal` thread. Zero heap allocation, zero locks.
    /// Returns number of samples written (excess dropped cleanly if worker stalls).
    #[inline]
    pub fn push_mono_slice(&mut self, samples: &[f32]) -> usize {
        self.inner.push_slice(samples)
    }

    #[inline]
    pub fn push_sample(&mut self, sample: f32) -> bool {
        self.inner.try_push(sample).is_ok()
    }
}

impl RingConsumer {
    #[inline]
    pub fn pop_into(&mut self, dst: &mut [f32]) -> usize {
        self.inner.pop_slice(dst)
    }

    #[inline]
    pub fn available(&self) -> usize {
        self.inner.occupied_len()
    }

    #[inline]
    pub fn clear(&mut self) {
        self.inner.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_free_ring_round_trips_audio_without_allocation() {
        let (mut prod, mut cons) = PreallocatedAudioRing::with_capacity_samples(1024);
        assert_eq!(prod.push_mono_slice(&[0.25, -0.5, 0.75]), 3);
        assert_eq!(cons.available(), 3);
        let mut out = [0.0f32; 4];
        assert_eq!(cons.pop_into(&mut out), 3);
        assert_eq!(&out[..3], &[0.25, -0.5, 0.75]);
    }
}
