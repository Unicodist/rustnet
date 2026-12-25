//! The `System.IO.Compression` namespace: so far, how hard to compress. The
//! streams and archives are not available yet.

/// `CompressionLevel`: whether to compress fast or well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CompressionLevel {
    /// `Optimal`: a balance of size and speed.
    #[default]
    Optimal,
    /// `Fastest`: as fast as possible, even if the result is larger.
    Fastest,
    /// `NoCompression`
    NoCompression,
    /// `SmallestSize`: as small as possible, even if it takes long.
    SmallestSize,
}

/// `ZstandardCompressionOptions`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ZstandardCompressionOptions {
    /// `Quality`: from 1 (fast) to 22 (small), or below 0 to be faster
    /// still. 0 is the default, which is 3.
    pub quality: i32,
    /// `EnableLongDistanceMatching`: finds repetitions that are far apart,
    /// at the cost of memory.
    pub enable_long_distance_matching: bool,
}
