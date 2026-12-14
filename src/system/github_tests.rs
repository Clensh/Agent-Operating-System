use super::*;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn device_login_forwards_only_a_valid_code_and_registers_https_once() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let gh = home.join("gh");
    fs::write(&gh, r#"#!/bin/sh
set -eu
test -z "${GITHUB_TOKEN:-}${GH_TOKEN:-}"
if [ "$(uname -s)" = Linux ]; then test -n "${DBUS_SESSION_BUS_ADDRESS:-}"; fi
case "$1 $2" in
  'auth status') test -f signed-in;;
  'auth login')
    echo 'copy your one-time code: bad-code extra' >&2
    echo 'First copy your one-time code: ABCD-1234' >&2
    echo 'never return raw auth output' >&2
    touch signed-in;;
  'api --hostname') echo sample-user;;
  'auth setup-git') git config --global credential.https://github.com.helper "!gh auth git-credential";;
  *) exit 2;;
esac
"#).unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
    let client = Client {
        home,
        path: env::join_paths([home, Path::new("/usr/bin"), Path::new("/bin")]).unwrap(),
    };
    assert_eq!(
        client.connect(Action::Status, |_| panic!()).await.unwrap()["state"],
        "signed_out"
    );
    assert!(!home.join(".config/gh").exists());
    let mut received = String::new();
    let result = client
        .connect(Action::Login, |s| received = s.to_owned())
        .await
        .unwrap();
    assert_eq!(received, "ABCD-1234");
    assert_eq!(
        result,
        json!({"state":"ready","account":"sample-user","https":true})
    );
    assert_eq!(
        client.connect(Action::Login, |_| panic!()).await.unwrap(),
        result
    );
    fs::write(
        &gh,
        "#!/bin/sh\necho 'unexpected login failure' >&2\nexit 1\n",
    )
    .unwrap();
    assert!(client.connect(Action::Login, |_| panic!()).await.is_err());
}
