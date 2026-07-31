use uuid::Uuid;

pub struct OrderId {
    value: Uuid,
}

impl OrderId {
    pub fn new() -> Self {
        Self {
            value: Uuid::new_v4(),
        }
    }
}
