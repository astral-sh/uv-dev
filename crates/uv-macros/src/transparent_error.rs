use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Ident};

pub(crate) fn derive_impl(input: DeriveInput) -> syn::Result<TokenStream> {
    let Data::Enum(data) = input.data else {
        return Err(syn::Error::new_spanned(
            input.ident,
            "TransparentError requires an error enum",
        ));
    };
    let mut arms = Vec::new();
    let mut fallback = false;
    for variant in data.variants {
        let transparent = variant.attrs.iter().any(|attr| {
            attr.path().is_ident("error")
                && attr
                    .parse_args::<Ident>()
                    .is_ok_and(|value| value == "transparent")
        });
        if !transparent {
            fallback = true;
            continue;
        }
        let name = variant.ident;
        let field = variant
            .fields
            .iter()
            .next()
            .filter(|_| variant.fields.len() == 1)
            .ok_or_else(|| syn::Error::new_spanned(&name, "expected one transparent field"))?;
        let pattern = if let Some(field) = &field.ident {
            quote! { Self::#name { #field: error } }
        } else {
            quote! { Self::#name(error) }
        };
        arms.push(quote! {
            #pattern => Some(error.error_ref()),
        });
    }
    let fallback = fallback.then(|| quote! { _ => None, });
    let name = input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::uv_errors::TransparentError for #name #ty_generics #where_clause {
            fn transparent_error(&self) -> Option<&(dyn ::std::error::Error + 'static)> {
                use ::uv_errors::transparent::ErrorRef as _;
                match self {
                    #(#arms)*
                    #fallback
                }
            }
        }
    })
}
