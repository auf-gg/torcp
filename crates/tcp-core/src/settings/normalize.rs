//! Tolerant per-field defaults/range checks from Functions.GetSettings.
use super::*;

fn prototype(path: &str) -> Result<Value, Error> {
    Ok(match path {
        "transports" => Value::try_from(TransportSettings::default())?,
        "hidden_services" => Value::try_from(HiddenServiceSettings::default())?,
        "hidden_services[].ports" => Value::try_from(HiddenServicePort::default())?,
        "exit_proxies" => Value::try_from(ExitProxySettings::default())?,
        _ => Value::String(String::new()),
    })
}

fn reject(default: &Value, path: &str, warnings: &mut Vec<Warning>) -> Value {
    warnings.push(Warning {
        path: path.into(),
        message: "invalid type, choice or range; using default".into(),
    });
    default.clone()
}

pub(super) fn merge(
    input: &Value,
    default: &Value,
    path: &str,
    warnings: &mut Vec<Warning>,
) -> Result<Value, Error> {
    if let Some(spec) = schema::FIELD_SPECS
        .iter()
        .chain(collections::COLLECTION_SPECS)
        .find(|s| s.path == path)
    {
        let valid = if spec.choices.is_empty() {
            input
                .as_integer()
                .is_some_and(|n| (spec.min..=spec.max).contains(&n))
        } else {
            input.as_str().is_some_and(|s| spec.choices.contains(&s))
        };
        if !valid {
            return Ok(reject(default, path, warnings));
        }
    }
    // ResetOptions accepts only the four menu refresh intervals, not intermediate ms.
    if path == "circuits.update_interval"
        && !input
            .as_integer()
            .is_some_and(|n| [0, 500, 1000, 4000].contains(&n))
    {
        return Ok(reject(default, path, warnings));
    }
    Ok(match (input, default) {
        (Value::Table(input), Value::Table(default)) => {
            let dynamic = matches!(path, "templates" | "server_transport_options");
            let mut result = if dynamic {
                toml::Table::new()
            } else {
                default.clone()
            };
            for (key, value) in input {
                let next = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                if let Some(default) = default.get(key) {
                    result.insert(key.clone(), merge(value, default, &next, warnings)?);
                } else if dynamic {
                    result.insert(
                        key.clone(),
                        merge(value, &Value::String(String::new()), &next, warnings)?,
                    );
                }
                // Unknown program keys are deliberately ignored.
            }
            Value::Table(result)
        }
        (Value::Array(input), Value::Array(_)) => {
            let prototype = prototype(path)?;
            Value::Array(
                input
                    .iter()
                    .map(|value| merge(value, &prototype, &format!("{path}[]"), warnings))
                    .collect::<Result<_, _>>()?,
            )
        }
        (Value::String(_), Value::String(_))
        | (Value::Integer(_), Value::Integer(_))
        | (Value::Boolean(_), Value::Boolean(_)) => input.clone(),
        _ => reject(default, path, warnings),
    })
}
