use crate::error::NetErrorType;

impl NetErrorType {
    /// Human readable description of the error.
    pub fn description(&self) -> String {
        match self {
            NetErrorType::Unauthorized => "Unauthorized: endpoint lacks required authorization for this command".to_owned(),
            NetErrorType::InvalidCommand(command) => format!("Invalid command: {command}"),
            NetErrorType::InvalidArgument(argument) => {
                format!("Invalid argument: {argument}")
            }
            NetErrorType::Timeout => "Timeout: no response arrived in time".to_owned(),
            NetErrorType::Unavailable(reason) => format!("Unavailable: {reason}"),
        }
    }
}
