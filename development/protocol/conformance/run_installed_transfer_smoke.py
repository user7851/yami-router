"""Exercise the installed Python Transfer owner over verified localhost TLS."""

import asyncio
import datetime

import grpc
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import NameOID

from router_native import ExpectedTransferResult, RemoteTlsConfig, RouterInstance
from run_python_transfer_smoke import AUTH, DATA, DIGEST, MEDIA_TYPE, TransferModule, rpc


def identity():
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (
        x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
        .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(hours=1))
        .add_extension(x509.SubjectAlternativeName([x509.DNSName("localhost")]), critical=False)
        .sign(key, hashes.SHA256()).public_bytes(serialization.Encoding.PEM)
    )
    pem = key.private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()
    )
    return cert, grpc.ssl_server_credentials([(pem, cert)])


async def update_of(call, kind):
    async with asyncio.timeout(4):
        while True:
            update = await call.next_update()
            assert update["invocation_id"] == call.invocation_id, update
            if update["type"] == kind:
                return update
            assert update["type"] not in ("closed", "terminal"), update


async def unavailable(call, transfer_id):
    try:
        await call.read_transfer_result(transfer_id, offset=0, max_bytes=4)
    except RuntimeError:
        return
    raise AssertionError("ineligible handle resolved Transfer bytes")


async def run(cert, credentials, mode):
    module = TransferModule(mode, installed_owner=True)
    server = grpc.aio.server(maximum_concurrent_rpcs=2)
    rpc.add_ModuleLinkServicer_to_server(module, server)
    port = server.add_secure_port("[::1]:0", credentials)
    await server.start()
    try:
        config = RemoteTlsConfig(
            module_id="module-a", endpoint=f"https://localhost:{port}", capability_id="lookup",
            operation_id="lookup", operation_version="1.0", credential_ref="fixture/router",
            ca_pem=cert.decode(), enable_transfer_results=True, timeout_seconds=4,
        )
        router = await RouterInstance.create_from_config(config, bearer_token=AUTH.removeprefix("Bearer "))
        async with router:
            expected = ExpectedTransferResult(length=len(DATA), sha256=DIGEST.value, media_type=MEDIA_TYPE)
            call = await router.invoke({"name": "first"}, "events", expected_transfer_result=expected)
            await asyncio.wait_for(module.receipt_observed.wait(), 4)
            transfer_id = module.last_grant.transfer_id.value
            await unavailable(call, transfer_id)  # Wire ID plus receipt is not public read authority.
            if mode in ("receipt-error", "early-reference", "wrong-reference"):
                try:
                    terminal = await update_of(call, "terminal")
                    assert terminal["outcome"] != "succeeded", terminal
                except RuntimeError as error:
                    assert "Transfer result exchange failed" in str(error), error
                await unavailable(call, transfer_id)
                assert (module.connects, module.opens, module.receipts) == (1, 1, 1)
                print(f"Installed Python Transfer: {mode}")
                return
            event = await update_of(call, "event")
            part, = event["data"]
            assert part == {
                "transfer_id": transfer_id, "media_kind": "binary", "media_type": MEDIA_TYPE,
                "encoding": "identity", "length": len(DATA),
                "digest": {"algorithm": "sha256", "value": DIGEST.value},
                "expires_unix_ms": module.receipt_expiry,
            }, part
            await unavailable(call, transfer_id + "-forged")
            if mode != "cancel":
                assert (await update_of(call, "terminal"))["outcome"] == "succeeded"
            fragments = [await call.read_transfer_result(transfer_id, offset=offset, max_bytes=2)
                         for offset in (0, 2, 4)]
            assert fragments == [DATA[:2], DATA[2:], b""]
            if mode == "success":
                other = await router.invoke({"name": "second"}, "events")
                await unavailable(other, transfer_id)
                assert (await update_of(other, "terminal"))["outcome"] == "succeeded"
                await call.cancel()  # Also revokes a retained successful result.
            elif mode == "expiry":
                await asyncio.sleep(5.05)  # Past the original grant deadline, irrespective of wall-clock expiry.
                assert router.is_ready()
            elif mode == "cancel":
                await call.cancel()
            elif mode == "close":
                await router.close()
            await unavailable(call, transfer_id)
            assert (module.connects, module.opens, module.receipts) == (1, 1, 1)
    finally:
        await server.stop(grace=None)
    print(f"Installed Python Transfer: {mode}")


async def main():
    cert, credentials = identity()
    for mode in ("success", "cancel", "expiry", "close", "receipt-error", "wrong-reference", "early-reference"):
        await run(cert, credentials, mode)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled (without -O).")
    asyncio.run(main())
