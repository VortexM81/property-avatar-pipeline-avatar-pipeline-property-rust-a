use std::env;

use reqwest::blocking::Client;
use serde_json::{json, Value};

const BASE_URL: &str = "https://api.infrai.cc/v1";

#[derive(Debug, PartialEq)]
enum ServiceError {
    MissingKey,
    InvalidAvatar(String),
    Api {
        code: String,
        message: String,
        status: u16,
    },
    Transport(String),
}

#[derive(Debug, PartialEq)]
struct AvatarRequest {
    filename: String,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    user_id: String,
}

#[derive(Debug, PartialEq)]
struct AvatarResult {
    user_id: String,
    image: String,
}

struct InfraiClient {
    key: String,
    client: Client,
}

impl InfraiClient {
    fn from_env() -> Result<Self, ServiceError> {
        let key = env::var("INFRAI_API_KEY").map_err(|_| ServiceError::MissingKey)?;
        Ok(Self {
            key,
            client: Client::new(),
        })
    }

    fn request(&self, method: &str, path: &str, body: &str) -> Result<String, ServiceError> {
        if method.is_empty() || path.is_empty() || body.is_empty() || self.key.is_empty() {
            return Err(ServiceError::Transport("request is incomplete".into()));
        }
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|error| ServiceError::Transport(error.to_string()))?;
        let response = self
            .client
            .request(method, format!("{}{}", BASE_URL, path))
            .bearer_auth(&self.key)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_owned())
            .send()
            .map_err(|error| ServiceError::Transport(error.to_string()))?;
        let status = response.status();
        let envelope: Value = response
            .json()
            .map_err(|error| ServiceError::Transport(error.to_string()))?;
        if !status.is_success() || envelope.get("ok") == Some(&Value::Bool(false)) {
            let error = envelope.get("error").cloned().unwrap_or(Value::Null);
            let code = error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("api_error")
                .to_owned();
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("request failed")
                .to_owned();
            return Err(ServiceError::Api {
                code,
                message,
                status: status.as_u16(),
            });
        }
        let data = envelope
            .get("data")
            .ok_or_else(|| ServiceError::Transport("response is missing data".into()))?;
        extract_image(data)
            .ok_or_else(|| ServiceError::Transport("response data has no image reference".into()))
    }

    fn crop_and_resize(
        &self,
        image_base64: &str,
        width: u32,
        height: u32,
    ) -> Result<String, ServiceError> {
        let crop =
            serde_json::to_string(&json!({ "image": { "base64": image_base64 }, "aspect": "1:1" }))
                .map_err(|error| ServiceError::Transport(error.to_string()))?;
        let cropped = self.request("POST", "/image/smart_crop", &crop)?;
        let image = if let Some((_, base64)) = cropped.split_once(",") {
            json!({ "base64": base64 })
        } else {
            json!({ "image_id": cropped })
        };
        let resize = serde_json::to_string(&json!({
            "image": image,
            "width": width,
            "height": height,
            "fit": "cover",
            "enlarge": false,
            "format": "webp",
        }))
        .map_err(|error| ServiceError::Transport(error.to_string()))?;
        self.request("POST", "/image/resize", &resize)
    }

    fn write_user_avatar(&self, user_id: &str, image: &str) -> Result<String, ServiceError> {
        let body =
            serde_json::to_string(&json!({ "user_id": user_id, "metadata": { "avatar": image } }))
                .map_err(|error| ServiceError::Transport(error.to_string()))?;
        let path = format!("/auth/user/update/{}", user_id);
        self.request("PATCH", &path, &body)
    }
}

fn extract_image(data: &Value) -> Option<String> {
    data.as_str().map(str::to_owned).or_else(|| {
        ["image", "url", "key", "id"]
            .iter()
            .find_map(|field| data.get(*field).and_then(Value::as_str).map(str::to_owned))
    })
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        output.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        output.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        output.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    output
}

fn validate_avatar(request: &AvatarRequest) -> Result<(), ServiceError> {
    if request.bytes.is_empty() {
        return Err(ServiceError::InvalidAvatar("avatar has no bytes".into()));
    }
    if request.width != request.height {
        return Err(ServiceError::InvalidAvatar("avatar must be square".into()));
    }
    Ok(())
}

fn process_avatar(
    client: &InfraiClient,
    request: AvatarRequest,
) -> Result<AvatarResult, ServiceError> {
    validate_avatar(&request)?;
    let image = base64_encode(&request.bytes);
    let processed = client.crop_and_resize(&image, request.width, request.height)?;
    client.write_user_avatar(&request.user_id, &processed)?;
    Ok(AvatarResult {
        user_id: request.user_id,
        image: processed,
    })
}

fn main() -> Result<(), ServiceError> {
    let client = InfraiClient::from_env()?;
    let result = process_avatar(
        &client,
        AvatarRequest {
            filename: "tenant-avatar.jpg".into(),
            bytes: vec![
                0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
                0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
                0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
                0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99,
                0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
            ],
            width: 512,
            height: 512,
            user_id: "tenant-42".into(),
        },
    )?;
    println!("avatar stored for {} at {}", result.user_id, result.image);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_square_avatar_is_rejected_before_remote_calls() {
        let request = AvatarRequest {
            filename: "id.jpg".into(),
            bytes: vec![7],
            width: 640,
            height: 480,
            user_id: "u-1".into(),
        };
        assert_eq!(
            validate_avatar(&request),
            Err(ServiceError::InvalidAvatar("avatar must be square".into()))
        );
    }
}
