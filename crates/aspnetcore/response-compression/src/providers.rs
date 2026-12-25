//! `ICompressionProvider` and the built-in ones.

use bytes::BytesMut;
use flate2::write::GzEncoder;
use parking_lot::Mutex;
use rustnet_extensions_dependency_injection_abstractions::{IServiceProvider, Injectable, ServiceProviderExt};
use rustnet_extensions_options::IOptions;
use rustnet_io::compression::CompressionLevel;
#[cfg(feature = "zstd")]
use rustnet_io::compression::ZstandardCompressionOptions;
use rustnet_system::Result;
use std::fmt;
use std::io::{self, Write};
use std::sync::Arc;

/// `ICompressionProvider`: one content encoding.
///
/// ```
/// use rustnet_aspnetcore_response_compression::*;
/// use std::io::{self, Write};
///
/// /// `Content-Encoding: deflate`
/// struct DeflateCompressionProvider;
///
/// impl ICompressionProvider for DeflateCompressionProvider {
///     fn encoding_name(&self) -> &str {
///         "deflate"
///     }
///
///     fn create_stream(&self, output: CompressionOutput) -> rustnet_system::Result<Box<dyn CompressionStream>> {
///         Ok(Box::new(Deflate(flate2::write::ZlibEncoder::new(output, flate2::Compression::fast()))))
///     }
/// }
///
/// struct Deflate(flate2::write::ZlibEncoder<CompressionOutput>);
///
/// impl Write for Deflate {
///     fn write(&mut self, data: &[u8]) -> io::Result<usize> {
///         self.0.write(data)
///     }
///     fn flush(&mut self) -> io::Result<()> {
///         self.0.flush()
///     }
/// }
///
/// impl CompressionStream for Deflate {
///     fn finish(self: Box<Self>) -> io::Result<()> {
///         self.0.finish().map(drop)
///     }
/// }
///
/// let mut options = ResponseCompressionOptions::default();
/// options.providers.add(DeflateCompressionProvider).add_typed::<GzipCompressionProvider>();
/// ```
pub trait ICompressionProvider: Send + Sync + 'static {
    /// `EncodingName`: the name in `Accept-Encoding` and `Content-Encoding`.
    fn encoding_name(&self) -> &str;

    /// `SupportsFlush`: whether flushing the stream gets everything out that
    /// was written to it. If not, a response is only sent as its compressed
    /// data comes out.
    fn supports_flush(&self) -> bool {
        true
    }

    /// `CreateStream(outputStream)`: compresses one response into `output`.
    fn create_stream(&self, output: CompressionOutput) -> Result<Box<dyn CompressionStream>>;
}

/// The stream of [`ICompressionProvider::create_stream`]: compresses what is
/// written to it.
///
/// It gets at most 64 KiB at a time, and should not block.
pub trait CompressionStream: Write + Send {
    /// `Dispose()`: writes the end of the compressed data. Not called for a
    /// response that fails.
    fn finish(self: Box<Self>) -> io::Result<()>;
}

/// Where a [`CompressionStream`] writes the compressed data: the response.
#[derive(Clone, Default)]
pub struct CompressionOutput(Arc<Mutex<BytesMut>>);

impl CompressionOutput {
    /// Moves what has been written to the end of `output`.
    pub(crate) fn drain_to(&self, output: &mut BytesMut) {
        let mut data = self.0.lock();
        if output.is_empty() {
            std::mem::swap(output, &mut data);
        } else {
            output.extend_from_slice(&data);
        }
        data.clear();
    }
}

impl Write for CompressionOutput {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl fmt::Debug for CompressionOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompressionOutput").field("length", &self.0.lock().len()).finish()
    }
}

/// `services.configure::<TOptions>(...)`, else the defaults.
fn options<T: Clone + Default + Send + Sync + 'static>(services: &dyn IServiceProvider) -> Result<T> {
    Ok(match services.get_service::<dyn IOptions<T>>()? {
        Some(options) => T::clone(&*options.value()?),
        None => T::default(),
    })
}

/// `GzipCompressionProviderOptions`
#[derive(Debug, Clone)]
pub struct GzipCompressionProviderOptions {
    /// `Level`: `Fastest` by default.
    pub level: CompressionLevel,
}

impl Default for GzipCompressionProviderOptions {
    fn default() -> Self {
        Self { level: CompressionLevel::Fastest }
    }
}

/// `GzipCompressionProvider`: `Content-Encoding: gzip`, which every client
/// understands.
#[derive(Debug, Clone, Default)]
pub struct GzipCompressionProvider {
    options: GzipCompressionProviderOptions,
}

impl GzipCompressionProvider {
    /// `new GzipCompressionProvider(options)`
    pub fn new(options: GzipCompressionProviderOptions) -> Self {
        Self { options }
    }
}

impl Injectable for GzipCompressionProvider {
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        options(services).map(Self::new)
    }
}

impl ICompressionProvider for GzipCompressionProvider {
    fn encoding_name(&self) -> &str {
        "gzip"
    }

    fn create_stream(&self, output: CompressionOutput) -> Result<Box<dyn CompressionStream>> {
        let level = match self.options.level {
            CompressionLevel::NoCompression => 0,
            CompressionLevel::Fastest => 1,
            CompressionLevel::Optimal => 6,
            CompressionLevel::SmallestSize => 9,
        };
        Ok(Box::new(GzEncoder::new(output, flate2::Compression::new(level))))
    }
}

impl CompressionStream for GzEncoder<CompressionOutput> {
    fn finish(self: Box<Self>) -> io::Result<()> {
        GzEncoder::finish(*self).map(drop)
    }
}

/// `BrotliCompressionProviderOptions`
#[derive(Debug, Clone)]
pub struct BrotliCompressionProviderOptions {
    /// `Level`: `Fastest` by default. `SmallestSize` is some hundred times
    /// slower: use it for [files compressed in advance](crate#files), not
    /// here.
    pub level: CompressionLevel,
}

impl Default for BrotliCompressionProviderOptions {
    fn default() -> Self {
        Self { level: CompressionLevel::Fastest }
    }
}

/// `BrotliCompressionProvider`: `Content-Encoding: br`. Browsers only accept
/// it over HTTPS and from `localhost`.
#[derive(Debug, Clone, Default)]
pub struct BrotliCompressionProvider {
    options: BrotliCompressionProviderOptions,
}

impl BrotliCompressionProvider {
    /// `new BrotliCompressionProvider(options)`
    pub fn new(options: BrotliCompressionProviderOptions) -> Self {
        Self { options }
    }
}

impl Injectable for BrotliCompressionProvider {
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        options(services).map(Self::new)
    }
}

type BrotliEncoder = brotli::CompressorWriter<CompressionOutput>;

/// The piece in which the Brotli encoder hands over its output.
const BROTLI_BUFFER: usize = 4096;

impl ICompressionProvider for BrotliCompressionProvider {
    fn encoding_name(&self) -> &str {
        "br"
    }

    fn create_stream(&self, output: CompressionOutput) -> Result<Box<dyn CompressionStream>> {
        // As in .NET's BrotliUtils.
        let quality = match self.options.level {
            CompressionLevel::NoCompression => 0,
            CompressionLevel::Fastest => 1,
            CompressionLevel::Optimal => 4,
            CompressionLevel::SmallestSize => 11,
        };
        Ok(Box::new(BrotliEncoder::new(output, BROTLI_BUFFER, quality, 22)))
    }
}

impl CompressionStream for BrotliEncoder {
    fn finish(self: Box<Self>) -> io::Result<()> {
        self.into_inner(); // writes the end
        Ok(())
    }
}

/// `ZstandardCompressionProviderOptions`
#[cfg(feature = "zstd")]
#[derive(Debug, Clone, Default)]
pub struct ZstandardCompressionProviderOptions {
    /// `CompressionOptions`
    pub compression_options: ZstandardCompressionOptions,
}

/// `ZstandardCompressionProvider`: `Content-Encoding: zstd`, which is
/// smaller than gzip and faster than Brotli.
#[cfg(feature = "zstd")]
#[derive(Debug, Clone, Default)]
pub struct ZstandardCompressionProvider {
    options: ZstandardCompressionProviderOptions,
}

/// Browsers refuse more than 8 MiB (RFC 9659).
#[cfg(feature = "zstd")]
const MAX_WINDOW_LOG: u32 = 23;

#[cfg(feature = "zstd")]
impl ZstandardCompressionProvider {
    /// `new ZstandardCompressionProvider(options)`. Fails if the quality is
    /// out of range.
    pub fn new(options: ZstandardCompressionProviderOptions) -> Result<Self> {
        let range = zstd::compression_level_range();
        let quality = options.compression_options.quality;
        if !range.contains(&quality) {
            return Err(rustnet_system::Exception::argument_out_of_range(
                "Quality",
                format!("The quality {quality} is not between {} and {}.", range.start(), range.end()),
            ));
        }
        Ok(Self { options })
    }
}

#[cfg(feature = "zstd")]
impl Injectable for ZstandardCompressionProvider {
    fn create(services: &dyn IServiceProvider) -> Result<Self> {
        Self::new(options(services)?)
    }
}

#[cfg(feature = "zstd")]
type ZstandardEncoder = zstd::stream::write::Encoder<'static, CompressionOutput>;

#[cfg(feature = "zstd")]
impl ICompressionProvider for ZstandardCompressionProvider {
    fn encoding_name(&self) -> &str {
        "zstd"
    }

    fn create_stream(&self, output: CompressionOutput) -> Result<Box<dyn CompressionStream>> {
        let options = &self.options.compression_options;
        // A context of its own for each response: a used one could leak data
        // of another.
        let mut encoder = ZstandardEncoder::new(output, options.quality)?;
        if options.enable_long_distance_matching {
            encoder.long_distance_matching(true)?;
        }
        if options.quality >= 20 || options.enable_long_distance_matching {
            encoder.window_log(MAX_WINDOW_LOG)?;
        }
        Ok(Box::new(encoder))
    }
}

#[cfg(feature = "zstd")]
impl CompressionStream for ZstandardEncoder {
    fn finish(self: Box<Self>) -> io::Result<()> {
        ZstandardEncoder::finish(*self).map(drop)
    }
}
