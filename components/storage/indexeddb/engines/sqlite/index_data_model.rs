/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use sea_query::Iden;

#[derive(Clone, Copy, Iden)]
pub enum Table {
    #[iden = "index_data"]
    IndexData,
    #[iden = "unique_index_data"]
    UniqueIndexData,
}

impl Table {
    pub const ALL: [Self; 2] = [Self::IndexData, Self::UniqueIndexData];

    pub fn for_index(unique: bool) -> Self {
        if unique {
            Self::UniqueIndexData
        } else {
            Self::IndexData
        }
    }
}

#[derive(Clone, Copy, Iden)]
pub enum Column {
    IndexId,
    Key,
    ObjectStoreId,
    ObjectKey,
}
