#[derive(Debug, Clone, PartialEq)]
pub enum OrderStatus {
    Created,
    Pending,
    Submitted,
    PartiallyFilled,
    Filled,
    Cancelled,
    Rejected,
    Expired,
}

impl OrderStatus {
    pub fn is_final(self) -> bool {
        matches!(
            self,
            Self::Filled | Self::Cancelled | Self::Rejected | Self::Expired
        )
    }
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Created | Self::Pending | Self::Submitted | Self::PartiallyFilled
        )
    }
    pub fn can_be_cancelled(self) -> bool {
        matches!(
            self,
            Self::Created | Self::Pending | Self::Submitted | Self::PartiallyFilled
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filled_status_is_final() {
        assert!(OrderStatus::Filled.is_final());
    }

    #[test]
    fn created_status_is_not_final() {
        assert!(!OrderStatus::Created.is_final());
    }

    #[test]
    fn created_status_is_active() {
        assert!(OrderStatus::Created.is_active());
    }

    #[test]
    fn rejected_status_is_not_active() {
        assert!(!OrderStatus::Rejected.is_active());
    }

    #[test]
    fn pending_order_can_be_cancelled() {
        assert!(OrderStatus::Pending.can_be_cancelled());
    }
}
