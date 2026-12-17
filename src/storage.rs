use crate::{db, required, App};
use anyhow::{ensure, Context, Result};
use object_store::{aws::AmazonS3Builder, path::Path, ObjectStore};
use sha2::{Digest, Sha256};
use std::{env, io::Write};

pub const LIMIT: usize = 5 * 1024 * 1024;

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn backend() -> Result<String> {
    let backend = env::var("FINANCE_STORAGE").unwrap_or_else(|_| "local".into());
    ensure!(
        ["local", "s3"].contains(&backend.as_str()),
        "FINANCE_STORAGE must be local or s3"
    );
    Ok(backend)
}

fn s3() -> Result<impl ObjectStore> {
    let endpoint = required("FINANCE_S3_ENDPOINT")?;
    let allow_http = env::var("FINANCE_S3_ALLOW_HTTP").as_deref() == Ok("1");
    Ok(AmazonS3Builder::new()
        .with_endpoint(endpoint)
        .with_bucket_name(required("FINANCE_S3_BUCKET")?)
        .with_region(env::var("FINANCE_S3_REGION").unwrap_or_else(|_| "us-east-1".into()))
        .with_access_key_id(required("FINANCE_S3_ACCESS_KEY")?)
        .with_secret_access_key(required("FINANCE_S3_SECRET_KEY")?)
        .with_virtual_hosted_style_request(false)
        .with_allow_http(allow_http)
        .build()
        .context("Invalid S3 configuration")?)
}

pub async fn put(
    app: &App,
    backend: &str,
    bank_key: &str,
    key: &str,
    bytes: Vec<u8>,
) -> Result<()> {
    if backend == "s3" {
        s3()?
            .put(&Path::from(format!("{bank_key}/{key}.pdf")), bytes.into())
            .await
            .context("Could not write the PDF to S3")?;
    } else {
        let dir = app.dir.join("pdf");
        db::private_dir(&dir).context("Could not create the PDF directory")?;
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(format!("{key}.pdf")))
            .context("Could not save the PDF locally")?;
        #[cfg(unix)]
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

pub async fn get(app: &App, backend: &str, bank_key: &str, key: &str) -> Result<Vec<u8>> {
    ensure!(
        key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid PDF storage key"
    );
    let bytes = if backend == "s3" {
        let response = s3()?
            .get(&Path::from(format!("{bank_key}/{key}.pdf")))
            .await?;
        ensure!(
            response.meta.size <= LIMIT as u64,
            "The PDF exceeds the size limit"
        );
        response.bytes().await?.to_vec()
    } else {
        use std::io::Read;
        let mut data = Vec::new();
        std::fs::File::open(app.dir.join("pdf").join(format!("{key}.pdf")))?
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut data)?;
        data
    };
    ensure!(
        bytes.len() <= LIMIT && digest(&bytes) == key,
        "The PDF checksum did not match or the file exceeds the size limit"
    );
    Ok(bytes)
}
