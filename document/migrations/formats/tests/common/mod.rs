use migration_core::{Payload, PayloadCodec};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub fn frozen_payload<Frozen: Serialize + DeserializeOwned>(live: &impl Serialize) -> Payload {
	let frozen: Frozen = serde_json::from_str(&serde_json::to_string(live).unwrap()).unwrap();
	Payload::encode(&frozen, PayloadCodec::Postcard).unwrap()
}
