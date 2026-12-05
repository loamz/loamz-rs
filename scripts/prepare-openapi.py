"""Prepare the OpenAPI Generator inputs. The vendored contracts stay untouched."""

import json
import sys
import zipfile
from pathlib import Path

import yaml


def replace(template, old, new, count=1):
    if template.count(old) != count:
        raise ValueError(f"upstream template changed near {old!r}")
    return template.replace(old, new)


def prepare_contract(source, target):
    spec = yaml.safe_load(source.read_text())
    spec["info"].setdefault("license", {"name": "Apache-2.0", "identifier": "Apache-2.0"})
    # Agents describes bearer auth in its info text but does not declare the scheme.
    if "security" not in spec:
        spec["components"].setdefault("securitySchemes", {})["bearer"] = {
            "type": "http", "scheme": "bearer", "bearerFormat": "JWT",
        }
        spec["security"] = [{"bearer": []}]
    public_paths = {}
    for route, path in spec["paths"].items():
        if path.get("x-internal"):
            continue
        public = {key: value for key, value in path.items()
                  if not isinstance(value, dict) or not value.get("x-internal")}
        if not any(isinstance(value, dict) and "responses" in value for value in public.values()):
            continue
        public_paths[route] = public
        for operation in public.values():
            if not isinstance(operation, dict) or "responses" not in operation:
                continue
            security = operation.get("security", spec["security"])
            if not security or {} in security:
                operation["x-loamz-public"] = True
            body = operation.get("requestBody", {}).get("content", {})
            if "application/octet-stream" in body:
                # utoipa represents bytes as array<int32>; the on-wire body is raw.
                body["application/octet-stream"]["schema"] = {"type": "string", "format": "binary"}
            media_types = set()
            for status, response in operation["responses"].items():
                if not str(status).startswith(("2", "3")):
                    continue
                for mime, media in response.get("content", {}).items():
                    media_types.add(mime)
                    if mime == "application/octet-stream":
                        media["schema"] = {"type": "string", "format": "binary"}
                    if mime != "application/json" and not mime.endswith("+json"):
                        operation["x-loamz-raw-response"] = True
                if str(status).startswith("3"):
                    operation["x-loamz-raw-response"] = True
            if media_types:
                operation["x-loamz-accept"] = ", ".join(sorted(media_types))
            for param in operation.get("parameters", []):
                if param.get("in") == "path" and param["name"] == "path":
                    param["x-loamz-file-path"] = True
    spec["paths"] = public_paths
    target.write_text(json.dumps(spec, indent=2))


def rust_templates(jar, dest):
    """Keep upstream model/operation generation, replacing only request/response glue."""
    with zipfile.ZipFile(jar) as archive:
        api = archive.read("rust/reqwest/api.mustache").decode()
        mod = archive.read("rust/reqwest/api_mod.mustache").decode()
        model = archive.read("rust/model.mustache").decode()

    # Preserve parameter structs and the operation loop. Omit stock error enums.
    operations = "{{#operations}}\n{{#operation}}\n"
    params_start = api.index(operations + "{{#vendorExtensions.x-group-parameters}}")
    params_end = api.index("{{#supportMultipleResponses}}")
    operations_start = api.index(operations + "{{#description}}\n/// {{{.}}}")
    api = (
        "{{>partial_header}}\nuse crate::models;\nuse loamz_core::Error;\n"
        "use super::configuration;\n" + api[params_start:params_end] + api[operations_start:]
    )
    api = replace(api, "Error<{{{operationIdCamelCase}}}Error>", "Error", count=2)
    start = "}}{{#isResponseFile}}{{#supportAsync}}"
    end = "{{/supportMultipleResponses}}{{/isResponseFile}}{{!"
    first = api[api.index(start):api.index(end) + len(end)]
    raw_open = "{{#vendorExtensions.x-loamz-raw-response}}"
    raw_close = "{{/vendorExtensions.x-loamz-raw-response}}"
    json_open = "{{^vendorExtensions.x-loamz-raw-response}}"
    api = replace(
        api, first,
        "}}" + raw_open + "reqwest::Response" + raw_close + json_open
        + "{{^returnType}}(){{/returnType}}{{{returnType}}}" + raw_close + "{{!",
        count=2,
    )

    api = replace(api, "configuration.base_path", 'configuration.base_url().as_str().trim_end_matches(\'/\')')
    api = replace(api, "crate::apis::urlencode(",
                  "crate::apis::encode_path({{#vendorExtensions.x-loamz-file-path}}true{{/vendorExtensions.x-loamz-file-path}}{{^vendorExtensions.x-loamz-file-path}}false{{/vendorExtensions.x-loamz-file-path}}, ")
    api = replace(api, "{{#isString}}){{/isString}}{{/pathParams}}",
                  "{{#isString}})?{{/isString}}{{/pathParams}}")

    # Binary request bodies can be supplied as bytes or a streaming reqwest body.
    # OpenAPI Generator gives binary bodies the std::path::PathBuf type by default.
    api = replace(api, "{{{dataType}}}{{/isUuid}}{{/isString}}",
                  "{{#isFile}}reqwest::Body{{/isFile}}{{^isFile}}{{{dataType}}}{{/isFile}}{{/isUuid}}{{/isString}}",
                  count=2)
    api = replace(api, "#[derive(Clone, Debug)]\npub struct", "#[derive(Debug)]\npub struct")
    # Authentication belongs to Transport. Keep operation-specific headers and forms.
    for _ in range(3):
        auth_start = api.index("    {{#hasAuthMethods}}")
        auth_end = api.index("    {{/hasAuthMethods}}\n", auth_start) + len("    {{/hasAuthMethods}}\n")
        api = api[:auth_start] + api[auth_end:]
    user_agent = api.index("    if let Some(ref user_agent)")
    api = api[:user_agent] + api[api.index("    {{#hasHeaderParams}}", user_agent):]

    body_start = api.index("    {{#hasBodyParam}}\n    {{#bodyParams}}")
    body_end = api.index("\n    let req = req_builder.build()?;", body_start)
    api = api[:body_start] + """    {{#bodyParams}}
    {{#isFile}}
    req_builder = req_builder.header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body({{{vendorExtensions.x-rust-param-identifier}}});
    {{/isFile}}
    {{^isFile}}
    req_builder = req_builder.json(&{{{vendorExtensions.x-rust-param-identifier}}});
    {{/isFile}}
    {{/bodyParams}}
""" + api[body_end:]
    api = replace(
        api, "    let req = req_builder.build()?;",
        """    {{#vendorExtensions.x-loamz-accept}}
    req_builder = req_builder.header(reqwest::header::ACCEPT, "{{{.}}}");
    {{/vendorExtensions.x-loamz-accept}}
    let req = req_builder.build()?;""",
    )
    # Both clients use the same async transport, including generated operations.
    api = api[:api.index("    let status = resp.status();")] + (
        raw_open + "\n    Ok(resp)\n" + raw_close + "\n"
        + json_open + "\n{{#returnType}}\n"
        + "    if !resp.status().is_success() {\n"
        + '        return Err(Error::Protocol("unexpected redirect for JSON response"));\n    }\n'
        + "    Ok(serde_json::from_slice(&resp.bytes().await?)?)\n"
        + "{{/returnType}}\n{{^returnType}}\n"
        + "    if !resp.status().is_success() {\n"
        + '        return Err(Error::Protocol("unexpected redirect"));\n    }\n    Ok(())\n'
        + "{{/returnType}}\n" + raw_close + "\n}\n\n{{/operation}}\n{{/operations}}\n"
    )
    api = replace(api, "configuration.client.request(", "configuration.request(")
    api = replace(
        api,
        "configuration.client.execute(",
        "configuration.execute{{#vendorExtensions.x-loamz-public}}_public{{/vendorExtensions.x-loamz-public}}(",
    )
    mod = (
        "pub use loamz_core::encode_path;\n\n"
        + mod[mod.index("pub fn parse_deep_object"):mod.index("/// Internal use only")]
        + mod[mod.index("{{#apiInfo}}"):]
    )
    dest.mkdir(parents=True, exist_ok=True)
    model = replace(
        model, 'with = "::serde_with::rust::double_option"',
        'deserialize_with = "loamz_core::deserialize_optional_nullable"',
    )
    (dest / "model.mustache").write_text(model)
    dest = dest / "reqwest"
    dest.mkdir(exist_ok=True)
    (dest / "api.mustache").write_text(api)
    (dest / "api_mod.mustache").write_text(mod)
    (dest / "configuration.mustache").write_text("pub type Configuration = loamz_core::Transport;\n")


if __name__ == "__main__":
    action, source, target = sys.argv[1:]
    {"contract": prepare_contract, "rust": rust_templates}[action](Path(source), Path(target))
