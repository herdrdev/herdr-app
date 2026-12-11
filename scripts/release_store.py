"""Existing release S3 adapter; every write has a server-side precondition."""
from dataclasses import dataclass
import json
from pathlib import Path
import re
import subprocess
import tempfile


class Conflict(RuntimeError):
    pass


@dataclass
class Object:
    body: bytes
    etag: str
    metadata: dict


class S3:
    def __init__(self, endpoint, bucket):
        self.args = ["aws", "--endpoint-url", endpoint, "s3api"]
        self.bucket = bucket

    def call(self, operation, key=None, *args):
        command = [*self.args, operation, "--bucket", self.bucket, "--output", "json", "--no-cli-pager"]
        if key is not None:
            command += ["--key", key]
        result = subprocess.run([*command, *args], capture_output=True, text=True, timeout=120)
        if result.returncode:
            code = re.search(r"\(([^)]+)\) when calling", result.stderr)
            code = code.group(1) if code else "CLI failure"
            if operation == "get-object" and code in ("NoSuchKey", "NotFound", "404"):
                return None
            if code in ("PreconditionFailed", "412", "ConditionalRequestConflict", "409"):
                raise Conflict(f"{operation}: {key}: {code}")
            raise RuntimeError(f"{operation}: {key}: {code}")
        return json.loads(result.stdout)

    def get(self, key):
        with tempfile.TemporaryDirectory(prefix="herdr-dmg-read-") as tmp:
            path = Path(tmp) / "object"
            data = self.call("get-object", key, str(path))
            return None if data is None else Object(path.read_bytes(), data["ETag"], data.get("Metadata", {}))

    def put(self, key, body, metadata, content_type, etag=None):
        with tempfile.TemporaryDirectory(prefix="herdr-dmg-put-") as tmp:
            path = Path(tmp) / "object"
            path.write_bytes(body)
            condition = ["--if-match", etag] if etag is not None else ["--if-none-match", "*"]
            self.call("put-object", key, "--body", str(path), "--metadata", json.dumps(metadata),
                      "--content-type", content_type, "--cache-control",
                      "no-cache" if "/latest.json" in key or key.count("/") == 1 else "public, max-age=31536000, immutable",
                      *condition)

    def keys(self):
        # AWS CLI automatically combines ListObjectsV2 pages. Used only to
        # identify the version of a pre-existing alias without our metadata.
        return [item["Key"] for item in self.call("list-objects-v2", None, "--prefix", "app/").get("Contents", [])]
