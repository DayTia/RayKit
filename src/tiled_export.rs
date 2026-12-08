use std::{ffi::OsString, path::Path};

use crate::vrimg_export::{Compression, read_exr_header};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorTreatment {
    #[default]
    Auto,
    SrgbToLinear,
    Preserve,
}
impl ColorTreatment {
    pub const CHOICES: [Self; 3] = [Self::Auto, Self::SrgbToLinear, Self::Preserve];
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::SrgbToLinear => "Linearize sRGB",
            Self::Preserve => "Preserve values",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => {
                "V-Ray treats regular images as sRGB and leaves HDR/EXR values unchanged."
            }
            Self::SrgbToLinear => "Interpret the input as sRGB and convert it to linear light.",
            Self::Preserve => {
                "Do not apply an sRGB transform. Use for already linear images or data maps."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Precision {
    #[default]
    Auto,
    Half,
    Full,
}
impl Precision {
    pub const CHOICES: [Self; 3] = [Self::Auto, Self::Half, Self::Full];
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "V-Ray default",
            Self::Half => "16-bit float",
            Self::Full => "32-bit float",
        }
    }
    fn cli(self) -> Option<(&'static str, u32)> {
        match self {
            Self::Auto => None,
            Self::Half => Some(("-half", 1)),
            Self::Full => Some(("-32bit", 2)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Encoding {
    pub compression: Compression,
    pub precision: Precision,
    pub color: ColorTreatment,
}

impl Encoding {
    pub fn append_args(self, args: &mut Vec<OsString>) {
        if let Some((keyword, _)) = self.compression.cli() {
            args.extend(["-compression".into(), keyword.into()]);
        }
        if let Some((flag, _)) = self.precision.cli() {
            args.push(flag.into());
        }
        let linear = match self.color {
            ColorTreatment::Auto => return,
            ColorTreatment::SrgbToLinear => "on",
            ColorTreatment::Preserve => "off",
        };
        args.extend(["-linear".into(), linear.into()]);
    }

    pub fn verify_output(self, path: &Path, tile_size: Option<u32>) -> Result<(), String> {
        let header = read_exr_header(path).map_err(|e| {
            format!("Could not verify the staged texture: {e}. No output was published.")
        })?;
        let Some((size, 1)) = header.tile_desc.filter(|_| header.tiled) else {
            return Err(
                "V-Ray did not produce a tiled OpenEXR with mip levels. No output was published."
                    .into(),
            );
        };
        if let Some(edge) = tile_size
            && size != [edge, edge]
        {
            return Err(format!(
                "V-Ray wrote {}×{} tiles instead of {edge}×{edge}. No output was published.",
                size[0], size[1]
            ));
        }
        if let Some((_, codec)) = self.compression.cli()
            && header.compression != codec
        {
            return Err(format!(
                "V-Ray did not use {} compression. No output was published.",
                self.compression.label()
            ));
        }
        if let Some((_, expected)) = self.precision.cli()
            && header.uniform_pixel_type != Some(expected)
        {
            return Err(format!(
                "V-Ray did not write {} channels. No output was published.",
                self.precision.label()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arguments_match_documented_flags_and_automatic_omits_overrides() {
        let mut args = Vec::new();
        Encoding::default().append_args(&mut args);
        assert!(args.is_empty());
        Encoding {
            compression: Compression::Piz,
            precision: Precision::Half,
            color: ColorTreatment::Preserve,
        }
        .append_args(&mut args);
        assert_eq!(
            args,
            ["-compression", "piz", "-half", "-linear", "off"].map(OsString::from)
        );
        args.clear();
        Encoding {
            color: ColorTreatment::SrgbToLinear,
            ..Default::default()
        }
        .append_args(&mut args);
        assert_eq!(args, ["-linear", "on"].map(OsString::from));
    }
}
