use hyper::Method;
use serde::{Deserialize, de::DeserializeOwned};

use crate::api::{DEADLINE, api_error};
use crate::model::null_as_default;
use crate::{Container, Docker, DockerError, Image, Network, Volume};

impl Docker {
    pub fn containers(&self) -> Result<Vec<Container>, DockerError> {
        self.get_json("/containers/json?all=1")
    }

    pub fn images(&self) -> Result<Vec<Image>, DockerError> {
        self.get_json("/images/json")
    }

    pub fn networks(&self) -> Result<Vec<Network>, DockerError> {
        self.get_json("/networks")
    }

    pub fn volumes(&self) -> Result<Vec<Volume>, DockerError> {
        #[derive(Deserialize)]
        struct Volumes {
            #[serde(rename = "Volumes", default, deserialize_with = "null_as_default")]
            volumes: Vec<Volume>,
        }

        Ok(self.get_json::<Volumes>("/volumes")?.volumes)
    }

    pub(crate) fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, DockerError> {
        let response = self.request(Method::GET, path, DEADLINE)?;
        if !response.status().is_success() {
            return Err(api_error(&response));
        }
        serde_json::from_slice(response.body())
            .map_err(|error| DockerError::Decode(error.to_string()))
    }
}
