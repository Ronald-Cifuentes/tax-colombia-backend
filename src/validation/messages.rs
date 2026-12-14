pub fn line(rule: &str, kind: Kind) -> &'static str {
    match (rule, kind) {
        ("alpha_num", _) => ":attribute sólo debe contener letras y números.",
        ("array", _) => ":attribute debe ser un conjunto.",
        ("after", _) => ":attribute debe ser una fecha posterior a :date.",
        ("after_or_equal", _) => ":attribute debe ser una fecha posterior o igual a :date.",
        ("before_or_equal", _) => ":attribute debe ser una fecha anterior o igual a :date.",
        ("between", Kind::Numeric) => {
            ":attribute tiene que estar entre :min - :max o no se establecio el atributo que define el minimo y maximo."
        }
        ("between", Kind::Array) => ":attribute tiene que tener entre :min - :max ítems.",
        ("between", Kind::Text) => ":attribute tiene que tener entre :min - :max caracteres.",
        ("boolean", _) => "El campo :attribute debe tener un valor verdadero o falso.",
        ("date_format", _) => ":attribute no corresponde al formato :format.",
        ("dian_dv", _) => "Error, el digito de verificacion no es valido para este NIT.",
        ("resolution_setting", _) => "La resolución no está configurada.",
        ("digits", _) => ":attribute debe tener :digits dígitos.",
        ("digits_between", _) => ":attribute debe tener entre :min y :max dígitos.",
        ("email", _) => ":attribute no es un correo válido",
        ("exists" | "in", _) => ":attribute es inválido.",
        ("integer", _) => ":attribute debe ser un número entero.",
        ("max", Kind::Numeric) => ":attribute no debe ser mayor a :max.",
        ("max", Kind::Array) => ":attribute no debe tener más de :max elementos.",
        ("max", Kind::Text) => ":attribute no debe ser mayor que :max caracteres.",
        ("min", Kind::Numeric) => "El tamaño de :attribute debe ser de al menos :min.",
        ("min", Kind::Array) => ":attribute debe tener al menos :min elementos.",
        ("min", Kind::Text) => ":attribute debe contener al menos :min caracteres.",
        ("numeric", _) => ":attribute debe ser numérico.",
        ("required_if", _) => "El campo :attribute es obligatorio cuando :other es :value.",
        ("required_unless", _) => {
            "El campo :attribute es obligatorio a menos que :other esté en :values."
        }
        ("required_with", _) => "El campo :attribute es obligatorio cuando :values está presente.",
        ("required_without", _) => {
            "El campo :attribute es obligatorio cuando :values no está presente."
        }
        ("size", Kind::Numeric) => "El tamaño de :attribute debe ser :size.",
        ("size", Kind::Array) => ":attribute debe contener :size elementos.",
        ("size", Kind::Text) => ":attribute debe contener :size caracteres.",
        ("string", _) => "El campo :attribute debe ser una cadena de caracteres.",
        ("unique", _) => "El campo :attribute ya ha sido registrado.",
        ("url", _) => "El formato :attribute es inválido.",
        _ => "El campo :attribute es obligatorio.",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Numeric,
    Array,
    Text,
}

pub fn attribute_name(attribute: &str, wildcard: bool) -> String {
    if wildcard {
        return attribute.to_owned();
    }
    match attribute {
        "name" => "nombre".to_owned(),
        "email" => "correo electrónico".to_owned(),
        "password" => "contraseña".to_owned(),
        "address" => "dirección".to_owned(),
        "phone" => "teléfono".to_owned(),
        "description" => "descripción".to_owned(),
        "date" => "fecha".to_owned(),
        "time" => "hora".to_owned(),
        "message" => "mensaje".to_owned(),
        other => snake(other).replace('_', " "),
    }
}

fn snake(attribute: &str) -> String {
    let mut snake = String::with_capacity(attribute.len() + 4);
    for (index, character) in attribute.char_indices() {
        if character.is_uppercase() {
            if index > 0 {
                snake.push('_');
            }
            snake.extend(character.to_lowercase());
        } else {
            snake.push(character);
        }
    }
    snake
}
