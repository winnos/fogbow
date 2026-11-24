pub(crate) mod mysql;
pub(crate) mod postgres;
pub(crate) mod sqlite;

use crate::{Admission, Error};

pub(crate) trait Engine: Sized {
    fn open(admission: &Admission) -> Result<Self, Error>;
    fn close(self) -> Result<(), Error>;
}
