//! XML της βάσης ως BLOB, όπως τα _z/_unz του db.py: zstd με το λεξικό της βάσης, ή zlib όσο δεν υπάρχει λεξικό.

use std::collections::HashMap;
use std::io::{Read, Write};

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

#[derive(Default)]
pub struct Codec {
    pub dicts: HashMap<u32, Vec<u8>>,
    pub active: Option<u32>,
}

impl Codec {
    pub fn pack(&self, xml: &str) -> std::io::Result<Vec<u8>> {
        let Some(dict) = self.active.and_then(|id| self.dicts.get(&id)) else {
            let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
            z.write_all(xml.as_bytes())?;
            return z.finish();
        };
        let mut z = zstd::bulk::Compressor::with_dictionary(9, dict)?;
        z.include_checksum(true)?;
        z.compress(xml.as_bytes())
    }

    pub fn unpack(&self, blob: &[u8]) -> std::io::Result<String> {
        let mut out = String::new();
        if !blob.starts_with(&ZSTD_MAGIC) {
            flate2::read::ZlibDecoder::new(blob).read_to_string(&mut out)?;
            return Ok(out);
        }
        let dict: &[u8] = match zstd::zstd_safe::get_dict_id_from_frame(blob) {
            Some(id) => self.dicts.get(&id.get()).ok_or_else(|| std::io::Error::other(format!("λείπει το λεξικό zstd {id}")))?,
            None => &[],
        };
        zstd::stream::read::Decoder::with_dictionary(blob, dict)?.read_to_string(&mut out)?;
        Ok(out)
    }
}

/// Λεξικό 112.640 bytes από δείγμα XML, όπως το train_dict του db.py.
pub fn train(sample: &[String]) -> std::io::Result<Vec<u8>> {
    zstd::dict::from_samples(sample, 112_640)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_and_without_dictionary() {
        // Άλλη έκδοση της zstd βγάζει άλλα bytes: όσο το web έχει Python 3.14, 1.5.7 (tests/codec.py).
        assert_eq!(zstd::zstd_safe::version_number(), 10507);
        let xml = |i: usize| format!("<invoice><mark>{}</mark><issuer>ΕΤΑΙΡΕΙΑ {}</issuer></invoice>", i * 7919, i % 13);
        let plain = Codec::default();
        assert_eq!(plain.unpack(&plain.pack(&xml(1)).unwrap()).unwrap(), xml(1));
        let dict = train(&(0..2000).map(xml).collect::<Vec<_>>()).unwrap();
        let id = zstd::zstd_safe::get_dict_id_from_dict(&dict).unwrap().get();
        let codec = Codec { dicts: HashMap::from([(id, dict)]), active: Some(id) };
        let packed = codec.pack(&xml(5000)).unwrap();
        assert!(packed.starts_with(&ZSTD_MAGIC) && plain.unpack(&packed).is_err());
        assert_eq!(codec.unpack(&packed).unwrap(), xml(5000));
        assert_eq!(codec.unpack(&plain.pack(&xml(3)).unwrap()).unwrap(), xml(3)); // παλιά zlib δίπλα σε νέα zstd
    }
}
