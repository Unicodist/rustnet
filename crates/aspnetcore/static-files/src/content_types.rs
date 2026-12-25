//! `IContentTypeProvider` and `FileExtensionContentTypeProvider`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

/// `IContentTypeProvider`: finds the content type of a file.
pub trait IContentTypeProvider: Send + Sync {
    /// `TryGetContentType(subpath, out contentType)`
    fn try_get_content_type(&self, subpath: &str) -> Option<String>;
}

/// `FileExtensionContentTypeProvider`: content types by file extension,
/// with .NET's defaults. Extensions start with a period and ignore case.
///
/// ```
/// use rustnet_aspnetcore_static_files::*;
///
/// let mut types = FileExtensionContentTypeProvider::new();
/// types.set(".glb", "model/gltf-binary"); // provider.Mappings[".glb"] = ...
/// types.remove(".mp4");
/// assert_eq!(types.try_get_content_type("/a/SCENE.GLB").as_deref(), Some("model/gltf-binary"));
/// assert_eq!(types.try_get_content_type("/index.html").as_deref(), Some("text/html"));
/// assert_eq!(types.try_get_content_type("/film.mp4"), None);
/// ```
#[derive(Clone)]
pub struct FileExtensionContentTypeProvider {
    /// By lower-case extension, with its period.
    mappings: HashMap<Cow<'static, str>, Cow<'static, str>>,
}

impl FileExtensionContentTypeProvider {
    /// `new FileExtensionContentTypeProvider()`: the default mappings.
    pub fn new() -> Self {
        let pairs = DEFAULTS.iter().flat_map(|(content_type, extensions)| {
            extensions.split_ascii_whitespace().map(|extension| (extension.into(), (*content_type).into()))
        });
        Self { mappings: pairs.collect() }
    }

    /// `new FileExtensionContentTypeProvider(mapping)`: only these mappings.
    pub fn with_mappings<K: AsRef<str>, V: Into<String>>(mappings: impl IntoIterator<Item = (K, V)>) -> Self {
        let mut provider = Self { mappings: HashMap::new() };
        for (extension, content_type) in mappings {
            provider.set(extension.as_ref(), content_type);
        }
        provider
    }

    /// `Mappings[extension]`
    pub fn get(&self, extension: &str) -> Option<&str> {
        let found = if extension.bytes().any(|b| b.is_ascii_uppercase()) {
            self.mappings.get(extension.to_ascii_lowercase().as_str())
        } else {
            self.mappings.get(extension)
        };
        found.map(|content_type| &**content_type)
    }

    /// `Mappings[extension] = contentType`
    pub fn set(&mut self, extension: &str, content_type: impl Into<String>) {
        self.mappings.insert(extension.to_ascii_lowercase().into(), content_type.into().into());
    }

    /// `Mappings.Remove(extension)`: files with it are no longer served.
    pub fn remove(&mut self, extension: &str) -> bool {
        self.mappings.remove(extension.to_ascii_lowercase().as_str()).is_some()
    }
}

impl IContentTypeProvider for FileExtensionContentTypeProvider {
    fn try_get_content_type(&self, subpath: &str) -> Option<String> {
        self.get(&subpath[subpath.rfind('.')?..]).map(str::to_owned)
    }
}

impl Default for FileExtensionContentTypeProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FileExtensionContentTypeProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileExtensionContentTypeProvider").field("mappings", &self.mappings.len()).finish()
    }
}

/// .NET's table, grouped by content type.
#[rustfmt::skip]
const DEFAULTS: &[(&str, &str)] = &[
    ("application/atom+xml", ".atom"),
    ("application/directx", ".x"),
    ("application/envoy", ".evy"),
    ("application/font-woff", ".woff"),
    ("application/fractals", ".fif"),
    ("application/futuresplash", ".spl"),
    ("application/hta", ".hta"),
    ("application/internet-property-stream", ".acx"),
    ("application/java-archive", ".jar"),
    ("application/json", ".json"),
    ("application/liquidmotion", ".jck .jcz"),
    ("application/mac-binhex40", ".hqx"),
    ("application/manifest+json", ".webmanifest"),
    ("application/msaccess", ".accdb .accde .accdt"),
    ("application/msword", ".doc .dot"),
    ("application/octet-stream", ".aaf .aca .afm .asd .asi .bin .chm .cur .deploy .dsp .dwp .emz .fla .hhk .hhp .inf .java .jpb .lpk .lzh .mdp .mix .msi .mso .ocx .pcx .pcz .pfb .pfm .prm .prx .psd .psm .psp .qxd .rar .sea .smi .snp .thn .toc .u32 .xsn .xtp"),
    ("application/oda", ".oda"),
    ("application/ogg", ".ogx"),
    ("application/oleobject", ".ods"),
    ("application/olescript", ".axs"),
    ("application/onenote", ".one .onea .onepkg .onetmp .onetoc .onetoc2"),
    ("application/opensearchdescription+xml", ".osdx"),
    ("application/pdf", ".pdf"),
    ("application/pics-rules", ".prf"),
    ("application/pkcs10", ".p10"),
    ("application/pkcs7-mime", ".p7c .p7m"),
    ("application/pkcs7-signature", ".p7s"),
    ("application/pkix-crl", ".crl"),
    ("application/postscript", ".ai .eps .ps"),
    ("application/rtf", ".rtf"),
    ("application/set-payment-initiation", ".setpay"),
    ("application/set-registration-initiation", ".setreg"),
    ("application/streamingmedia", ".ssm"),
    ("application/vnd.fdf", ".fdf"),
    ("application/vnd.microsoft.portable-executable", ".exe"),
    ("application/vnd.ms-cab-compressed", ".cab"),
    ("application/vnd.ms-excel", ".xla .xlc .xlm .xls .xlt .xlw"),
    ("application/vnd.ms-excel.addin.macroEnabled.12", ".xlam"),
    ("application/vnd.ms-excel.sheet.binary.macroEnabled.12", ".xlsb"),
    ("application/vnd.ms-excel.sheet.macroEnabled.12", ".xlsm"),
    ("application/vnd.ms-excel.template.macroEnabled.12", ".xltm"),
    ("application/vnd.ms-fontobject", ".eot"),
    ("application/vnd.ms-office.calx", ".calx"),
    ("application/vnd.ms-officetheme", ".thmx"),
    ("application/vnd.ms-pki.certstore", ".sst"),
    ("application/vnd.ms-pki.pko", ".pko"),
    ("application/vnd.ms-pki.seccat", ".cat"),
    ("application/vnd.ms-pki.stl", ".stl"),
    ("application/vnd.ms-powerpoint", ".pot .pps .ppt"),
    ("application/vnd.ms-powerpoint.addin.macroEnabled.12", ".ppam"),
    ("application/vnd.ms-powerpoint.presentation.macroEnabled.12", ".pptm"),
    ("application/vnd.ms-powerpoint.slide.macroEnabled.12", ".sldm"),
    ("application/vnd.ms-powerpoint.slideshow.macroEnabled.12", ".ppsm"),
    ("application/vnd.ms-powerpoint.template.macroEnabled.12", ".potm"),
    ("application/vnd.ms-project", ".mpp"),
    ("application/vnd.ms-visio.viewer", ".vdx"),
    ("application/vnd.ms-word.document.macroEnabled.12", ".docm"),
    ("application/vnd.ms-word.template.macroEnabled.12", ".dotm"),
    ("application/vnd.ms-works", ".wcm .wdb .wks .wps"),
    ("application/vnd.ms-xpsdocument", ".xps"),
    ("application/vnd.openxmlformats-officedocument.presentationml.presentation", ".pptx"),
    ("application/vnd.openxmlformats-officedocument.presentationml.slide", ".sldx"),
    ("application/vnd.openxmlformats-officedocument.presentationml.slideshow", ".ppsx"),
    ("application/vnd.openxmlformats-officedocument.presentationml.template", ".potx"),
    ("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", ".xlsx"),
    ("application/vnd.openxmlformats-officedocument.spreadsheetml.template", ".xltx"),
    ("application/vnd.openxmlformats-officedocument.wordprocessingml.document", ".docx"),
    ("application/vnd.openxmlformats-officedocument.wordprocessingml.template", ".dotx"),
    ("application/vnd.rn-realmedia", ".rm"),
    ("application/vnd.visio", ".vsd .vss .vst .vsw .vsx .vtx"),
    ("application/vnd.wap.wmlc", ".wmlc"),
    ("application/vnd.wap.wmlscriptc", ".wmlsc"),
    ("application/wasm", ".wasm"),
    ("application/winhlp", ".hlp"),
    ("application/x-bcpio", ".bcpio"),
    ("application/x-cdf", ".cdf"),
    ("application/x-compress", ".z"),
    ("application/x-compressed", ".tgz"),
    ("application/x-cpio", ".cpio"),
    ("application/x-csh", ".csh"),
    ("application/x-director", ".dcr .dir .dxr"),
    ("application/x-dvi", ".dvi"),
    ("application/x-font-ttf", ".ttc .ttf"),
    ("application/x-gtar", ".gtar"),
    ("application/x-gzip", ".gz"),
    ("application/x-hdf", ".hdf"),
    ("application/x-internet-signup", ".ins .isp"),
    ("application/x-iphone", ".iii"),
    ("application/x-java-applet", ".class"),
    ("application/x-latex", ".latex"),
    ("application/x-miva-compiled", ".mvc"),
    ("application/x-ms-application", ".application"),
    ("application/x-ms-manifest", ".manifest"),
    ("application/x-ms-reader", ".lit"),
    ("application/x-ms-vsto", ".vsto"),
    ("application/x-ms-wmd", ".wmd"),
    ("application/x-ms-wmz", ".wmz"),
    ("application/x-ms-xbap", ".xbap"),
    ("application/x-msaccess", ".mdb"),
    ("application/x-mscardfile", ".crd"),
    ("application/x-msclip", ".clp"),
    ("application/x-msdownload", ".dll"),
    ("application/x-msmediaview", ".m13 .m14 .mvb"),
    ("application/x-msmetafile", ".wmf"),
    ("application/x-msmoney", ".mny"),
    ("application/x-mspublisher", ".pub"),
    ("application/x-msschedule", ".scd"),
    ("application/x-msterminal", ".trm"),
    ("application/x-mswrite", ".wri"),
    ("application/x-netcdf", ".nc"),
    ("application/x-oleobject", ".hhc"),
    ("application/x-perfmon", ".pma .pmc .pml .pmr .pmw"),
    ("application/x-pkcs12", ".p12 .pfx"),
    ("application/x-pkcs7-certificates", ".p7b .spc"),
    ("application/x-pkcs7-certreqresp", ".p7r"),
    ("application/x-quicktimeplayer", ".qtl"),
    ("application/x-sh", ".sh"),
    ("application/x-shar", ".shar"),
    ("application/x-shockwave-flash", ".swf"),
    ("application/x-silverlight-app", ".xap"),
    ("application/x-smaf", ".mmf"),
    ("application/x-stuffit", ".sit"),
    ("application/x-sv4cpio", ".sv4cpio"),
    ("application/x-sv4crc", ".sv4crc"),
    ("application/x-tar", ".tar"),
    ("application/x-tcl", ".tcl"),
    ("application/x-tex", ".tex"),
    ("application/x-texinfo", ".texi .texinfo"),
    ("application/x-troff", ".roff .t .tr"),
    ("application/x-troff-man", ".man"),
    ("application/x-troff-me", ".me"),
    ("application/x-troff-ms", ".ms"),
    ("application/x-ustar", ".ustar"),
    ("application/x-wais-source", ".src"),
    ("application/x-x509-ca-cert", ".cer .crt .der"),
    ("application/x-zip-compressed", ".zip"),
    ("application/xaml+xml", ".xaml"),
    ("application/xhtml+xml", ".xht .xhtml"),
    ("audio/aac", ".aac"),
    ("audio/aiff", ".aifc .aiff"),
    ("audio/basic", ".au .snd"),
    ("audio/mid", ".mid .midi .rmi"),
    ("audio/mp4", ".m4a"),
    ("audio/mpeg", ".mp3"),
    ("audio/ogg", ".oga .spx"),
    ("audio/vnd.dlna.adts", ".adt .adts"),
    ("audio/wav", ".wav"),
    ("audio/x-aiff", ".aif"),
    ("audio/x-mpegurl", ".m3u"),
    ("audio/x-ms-wax", ".wax"),
    ("audio/x-ms-wma", ".wma"),
    ("audio/x-pn-realaudio", ".ra .ram"),
    ("audio/x-pn-realaudio-plugin", ".rpm"),
    ("audio/x-smd", ".smd .smx .smz"),
    ("drawing/x-dwf", ".dwf"),
    ("font/otf", ".otf"),
    ("font/woff2", ".woff2"),
    ("image/avif", ".avif"),
    ("image/bmp", ".bmp .dib"),
    ("image/cis-cod", ".cod"),
    ("image/gif", ".gif"),
    ("image/ief", ".ief"),
    ("image/jpeg", ".jpe .jpeg .jpg"),
    ("image/pjpeg", ".jfif"),
    ("image/png", ".png .pnz"),
    ("image/svg+xml", ".svg .svgz"),
    ("image/tiff", ".tif .tiff"),
    ("image/vnd.rn-realflash", ".rf"),
    ("image/vnd.wap.wbmp", ".wbmp"),
    ("image/webp", ".webp"),
    ("image/x-cmu-raster", ".ras"),
    ("image/x-cmx", ".cmx"),
    ("image/x-icon", ".ico"),
    ("image/x-jg", ".art"),
    ("image/x-portable-anymap", ".pnm"),
    ("image/x-portable-bitmap", ".pbm"),
    ("image/x-portable-graymap", ".pgm"),
    ("image/x-portable-pixmap", ".ppm"),
    ("image/x-rgb", ".rgb"),
    ("image/x-xbitmap", ".xbm"),
    ("image/x-xpixmap", ".xpm"),
    ("image/x-xwindowdump", ".xwd"),
    ("message/rfc822", ".eml .mht .mhtml .nws"),
    ("text/cache-manifest", ".appcache"),
    ("text/calendar", ".ical .icalendar .ics .ifb"),
    ("text/css", ".css"),
    ("text/csv", ".csv"),
    ("text/dlm", ".dlm"),
    ("text/h323", ".323"),
    ("text/html", ".htm .html .hxt"),
    ("text/iuls", ".uls"),
    ("text/javascript", ".js .mjs"),
    ("text/jscript", ".jsx"),
    ("text/markdown", ".markdown .md"),
    ("text/plain", ".asm .bas .c .cnf .cpp .h .map .txt .vcs .xdr"),
    ("text/richtext", ".rtx"),
    ("text/scriptlet", ".sct"),
    ("text/sgml", ".sgml"),
    ("text/tab-separated-values", ".tsv"),
    ("text/vbscript", ".vbs"),
    ("text/vnd.wap.wml", ".wml"),
    ("text/vnd.wap.wmlscript", ".wmls"),
    ("text/webviewhtml", ".htt"),
    ("text/x-component", ".htc"),
    ("text/x-hdml", ".hdml"),
    ("text/x-ms-odc", ".odc"),
    ("text/x-setext", ".etx"),
    ("text/x-vcard", ".vcf"),
    ("text/xml", ".disco .dtd .mno .vml .wsdl .xml .xsd .xsf .xsl .xslt"),
    ("video/3gpp", ".3gp .3gpp"),
    ("video/3gpp2", ".3g2 .3gp2"),
    ("video/mp4", ".m4v .mp4 .mp4v"),
    ("video/mpeg", ".m1v .mp2 .mpa .mpe .mpeg .mpg .mpv2"),
    ("video/ogg", ".ogg .ogv"),
    ("video/quicktime", ".mov .qt"),
    ("video/vnd.dlna.mpeg-tts", ".m2ts .ts .tts"),
    ("video/webm", ".webm"),
    ("video/x-flv", ".flv"),
    ("video/x-ivf", ".ivf"),
    ("video/x-la-asf", ".lsf .lsx"),
    ("video/x-ms-asf", ".asf .asr .asx .nsc"),
    ("video/x-ms-dvr", ".dvr-ms"),
    ("video/x-ms-wm", ".wm"),
    ("video/x-ms-wmp", ".wmp"),
    ("video/x-ms-wmv", ".wmv"),
    ("video/x-ms-wmx", ".wmx"),
    ("video/x-ms-wtv", ".wtv"),
    ("video/x-ms-wvx", ".wvx"),
    ("video/x-msvideo", ".avi"),
    ("video/x-sgi-movie", ".movie"),
    ("x-world/x-vrml", ".flr .wrl .wrz .xaf .xof"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_well_formed() {
        let count: usize = DEFAULTS.iter().map(|(_, extensions)| extensions.split_ascii_whitespace().count()).sum();
        assert_eq!(FileExtensionContentTypeProvider::new().mappings.len(), count, "no extension is listed twice");
        for (content_type, extensions) in DEFAULTS {
            assert_eq!(content_type.split('/').count(), 2, "{content_type}");
            for extension in extensions.split_ascii_whitespace() {
                assert!(extension.starts_with('.') && *extension == extension.to_ascii_lowercase(), "{extension}");
            }
        }
    }

    #[test]
    fn looks_at_the_last_extension() {
        let types = FileExtensionContentTypeProvider::new();
        let find = |path: &str| types.try_get_content_type(path);
        assert_eq!(find("/a.b/app.min.JS").as_deref(), Some("text/javascript"));
        assert_eq!(find("app.css").as_deref(), Some("text/css"));
        for path in ["", "/", "/readme", "/a.css/readme", "/a.", "/a.unknown"] {
            assert_eq!(find(path), None, "{path}");
        }
    }
}
