//! `validated_services`: per Connect service `Foo`, a `FooValidated` trait
//! and an `impl Foo for Validated<S>` (see `protovalidate_buffa::validated`).
//!
//! `FooValidated` mirrors the trait `protoc-gen-connect-rust` generates for
//! `Foo`, method for method, but bounds every response body and stream item
//! by `Validate` as well as `Encodable`, so the wrapper can validate what the
//! handler returns before it's encoded. Type paths and method names are
//! derived exactly as `protoc-gen-connect-rust` derives them.

use anyhow::{Context as _, Result};
use buffa_codegen::generated::compiler::CodeGeneratorRequest;
use buffa_codegen::generated::descriptor::{
    FileDescriptorProto, MethodDescriptorProto, ServiceDescriptorProto,
};
use buffa_codegen::idents::{make_field_ident, rust_path_to_tokens};
use heck::ToSnakeCase as _;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

/// One source's services: the file's key (its name, or its package with
/// `file_per_package`), its package, and the generated items.
pub(crate) struct ServiceFile {
    pub key: String,
    pub package: String,
    pub items: TokenStream,
}

/// Renders the services of every file being generated. `connect_module`
/// is where `protoc-gen-connect-rust`'s output is mounted (its service
/// traits live at `<connect_module>::<package>::<Service>`); message types
/// resolve under `proto_module`, as connect's `buffa_module` option does.
pub(crate) fn render(
    request: &CodeGeneratorRequest,
    proto_module: &str,
    connect_module: &str,
    file_per_package: bool,
    seal: Option<&super::Seal>,
) -> Result<Vec<ServiceFile>> {
    let mut config = buffa_codegen::CodeGenConfig::default();
    config.extern_paths = vec![(".".to_string(), proto_module.to_string())];
    let ctx = buffa_codegen::context::CodeGenContext::for_generate(
        &request.proto_file,
        &request.file_to_generate,
        &config,
    );
    let mut out: Vec<ServiceFile> = Vec::new();
    for name in &request.file_to_generate {
        let Some(file) = request
            .proto_file
            .iter()
            .find(|f| f.name.as_deref() == Some(name.as_str()))
        else {
            continue;
        };
        if file.service.is_empty() {
            continue;
        }
        let package = file.package.clone().unwrap_or_default();
        let mut items = TokenStream::new();
        for service in &file.service {
            items.extend(render_service(&ctx, file, service, connect_module, seal)?);
        }
        let key = if file_per_package {
            package.clone()
        } else {
            name.clone()
        };
        if let Some(existing) = out.iter_mut().find(|f| f.key == key) {
            existing.items.extend(items);
        } else {
            out.push(ServiceFile {
                key,
                package,
                items,
            });
        }
    }
    Ok(out)
}

/// How a method streams.
#[derive(Clone, Copy)]
enum Kind {
    Unary,
    ServerStream,
    ClientStream,
    Bidi,
}

fn kind(method: &MethodDescriptorProto) -> Kind {
    match (
        method.client_streaming.unwrap_or(false),
        method.server_streaming.unwrap_or(false),
    ) {
        (false, false) => Kind::Unary,
        (false, true) => Kind::ServerStream,
        (true, false) => Kind::ClientStream,
        (true, true) => Kind::Bidi,
    }
}

fn render_service(
    ctx: &buffa_codegen::context::CodeGenContext<'_>,
    file: &FileDescriptorProto,
    service: &ServiceDescriptorProto,
    connect_module: &str,
    seal: Option<&super::Seal>,
) -> Result<TokenStream> {
    let package = file.package.as_deref().unwrap_or_default();
    let service_name = service.name.as_deref().unwrap_or_default();
    let full_service = if package.is_empty() {
        service_name.to_string()
    } else {
        format!("{package}.{service_name}")
    };
    let connect_trait = rust_path_to_tokens(&if package.is_empty() {
        format!("{connect_module}::{service_name}")
    } else {
        format!(
            "{connect_module}::{}::{service_name}",
            package
                .split('.')
                .map(buffa_codegen::idents::escape_mod_ident)
                .collect::<Vec<_>>()
                .join("::")
        )
    });
    let validated_trait = format_ident!("{service_name}Validated");
    let doc = format!(
        " `{service_name}`, with every response body and stream item bounded by \
         [`Validate`](::protovalidate_buffa::Validate). Implement this and register \
         [`Validated`](::protovalidate_buffa::validated::Validated)`(service)`, which \
         implements `{service_name}` and validates requests, responses and stream items."
    );

    let mut trait_methods = Vec::new();
    let mut impl_methods = Vec::new();
    for method in &service.method {
        let method_name = method.name.as_deref().unwrap_or_default();
        let method_ident = make_field_ident(&method_name.to_snake_case());
        let input = type_path(
            ctx,
            method.input_type.as_deref().unwrap_or_default(),
            package,
        )?;
        let output = type_path(
            ctx,
            method.output_type.as_deref().unwrap_or_default(),
            package,
        )?;
        let svc = full_service.as_str();
        let rpc = method_name;
        let validated_body = quote! {
            impl ::connectrpc::Encodable<#output> + ::protovalidate_buffa::Validate + Send
        };
        let body = quote! { impl ::connectrpc::Encodable<#output> + Send };
        match kind(method) {
            Kind::Unary => {
                trait_methods.push(quote! {
                    fn #method_ident<'a>(
                        &'a self,
                        ctx: ::connectrpc::RequestContext,
                        request: ::connectrpc::ServiceRequest<'_, #input>,
                    ) -> impl ::std::future::Future<
                        Output = ::connectrpc::ServiceResult<#validated_body + use<'a, Self>>,
                    > + Send;
                });
                impl_methods.push(quote! {
                    fn #method_ident<'a>(
                        &'a self,
                        ctx: ::connectrpc::RequestContext,
                        request: ::connectrpc::ServiceRequest<'_, #input>,
                    ) -> impl ::std::future::Future<
                        Output = ::connectrpc::ServiceResult<#body + use<'a, S>>,
                    > + Send {
                        async move {
                            ::protovalidate_buffa::validated::check_request(request.view())?;
                            let response = self.0.#method_ident(ctx, request).await?;
                            ::protovalidate_buffa::validated::check_response(#svc, #rpc, &response.body)?;
                            Ok(response)
                        }
                    }
                });
            }
            Kind::ServerStream => {
                trait_methods.push(quote! {
                    fn #method_ident(
                        &self,
                        ctx: ::connectrpc::RequestContext,
                        request: ::connectrpc::ServiceRequest<'_, #input>,
                    ) -> impl ::std::future::Future<
                        Output = ::connectrpc::ServiceResult<
                            ::connectrpc::ServiceStream<#validated_body + use<Self>>,
                        >,
                    > + Send;
                });
                impl_methods.push(quote! {
                    fn #method_ident(
                        &self,
                        ctx: ::connectrpc::RequestContext,
                        request: ::connectrpc::ServiceRequest<'_, #input>,
                    ) -> impl ::std::future::Future<
                        Output = ::connectrpc::ServiceResult<
                            ::connectrpc::ServiceStream<#body + use<S>>,
                        >,
                    > + Send {
                        async move {
                            ::protovalidate_buffa::validated::check_request(request.view())?;
                            let response = self.0.#method_ident(ctx, request).await?;
                            Ok(response.map_body(|items| {
                                ::protovalidate_buffa::validated::server_stream(#svc, #rpc, items)
                            }))
                        }
                    }
                });
            }
            Kind::ClientStream => {
                trait_methods.push(quote! {
                    fn #method_ident<'a>(
                        &'a self,
                        ctx: ::connectrpc::RequestContext,
                        requests: ::connectrpc::InboundStream<#input>,
                    ) -> impl ::std::future::Future<
                        Output = ::connectrpc::ServiceResult<#validated_body + use<'a, Self>>,
                    > + Send;
                });
                impl_methods.push(quote! {
                    fn #method_ident<'a>(
                        &'a self,
                        ctx: ::connectrpc::RequestContext,
                        requests: ::connectrpc::InboundStream<#input>,
                    ) -> impl ::std::future::Future<
                        Output = ::connectrpc::ServiceResult<#body + use<'a, S>>,
                    > + Send {
                        async move {
                            let (requests, guard) =
                                ::protovalidate_buffa::validated::client_stream(requests);
                            let response = guard.finish(self.0.#method_ident(ctx, requests).await)?;
                            ::protovalidate_buffa::validated::check_response(#svc, #rpc, &response.body)?;
                            Ok(response)
                        }
                    }
                });
            }
            Kind::Bidi => {
                trait_methods.push(quote! {
                    fn #method_ident(
                        &self,
                        ctx: ::connectrpc::RequestContext,
                        requests: ::connectrpc::InboundStream<#input>,
                    ) -> impl ::std::future::Future<
                        Output = ::connectrpc::ServiceResult<
                            ::connectrpc::ServiceStream<#validated_body + use<Self>>,
                        >,
                    > + Send;
                });
                impl_methods.push(quote! {
                    fn #method_ident(
                        &self,
                        ctx: ::connectrpc::RequestContext,
                        requests: ::connectrpc::InboundStream<#input>,
                    ) -> impl ::std::future::Future<
                        Output = ::connectrpc::ServiceResult<
                            ::connectrpc::ServiceStream<#body + use<S>>,
                        >,
                    > + Send {
                        async move {
                            let (requests, guard) =
                                ::protovalidate_buffa::validated::client_stream(requests);
                            let response = guard.finish(self.0.#method_ident(ctx, requests).await)?;
                            Ok(response.map_body(|items| guard.server_stream(#svc, #rpc, items)))
                        }
                    }
                });
            }
        }
    }
    let allows = super::gen_allows();
    // With `sealed`, a private module holds the seal: only the wrapper
    // around a type implementing the bound satisfies it.
    let (seal_items, seal_bound) = seal.map_or_else(
        || (TokenStream::new(), TokenStream::new()),
        |seal| {
            let module = format_ident!("__{}_sealed", service_name.to_snake_case());
            let bound = rust_path_to_tokens(&seal_bound_path(&seal.bound, package, service_name));
            let wrapper = rust_path_to_tokens(&seal.wrapper);
            (
                quote! {
                    #[doc(hidden)]
                    mod #module {
                        pub trait Sealed {}
                        impl<S: #bound> Sealed for #wrapper<S> {}
                    }
                },
                quote! { #module::Sealed + },
            )
        },
    );
    Ok(quote! {
        #seal_items

        #[doc = #doc]
        pub trait #validated_trait: #seal_bound Send + Sync + 'static {
            #( #trait_methods )*
        }

        #allows
        impl<S: #validated_trait> #connect_trait for ::protovalidate_buffa::validated::Validated<S> {
            #( #impl_methods )*
        }
    })
}

/// A message type's Rust path, as `protoc-gen-connect-rust` resolves it.
fn type_path(
    ctx: &buffa_codegen::context::CodeGenContext<'_>,
    proto_fqn: &str,
    package: &str,
) -> Result<TokenStream> {
    let path = ctx
        .rust_type_relative(proto_fqn, package, 0)
        .with_context(|| format!("type {proto_fqn} not found in descriptor set"))?;
    Ok(rust_path_to_tokens(&path))
}

/// [`super::Seal::bound`] with its placeholders filled in: `{package}` as
/// the proto package's module path, `{service}` as the service's name.
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "`{package}` and `{service}` are the option's own placeholders, not format arguments"
)]
fn seal_bound_path(pattern: &str, package: &str, service: &str) -> String {
    let package_path = package
        .split('.')
        .filter(|p| !p.is_empty())
        .map(buffa_codegen::idents::escape_mod_ident)
        .collect::<Vec<_>>()
        .join("::");
    pattern
        .replace("{package}", &package_path)
        .replace("{service}", service)
        .replace("::::", "::")
        .trim_end_matches("::")
        .to_owned()
}
