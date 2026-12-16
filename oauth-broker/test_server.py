import json
import threading
import unittest
import urllib.parse
import urllib.request
import urllib.error
from http.server import ThreadingHTTPServer
import http.client
from server import make_form, InvalidRequest, clean_token_response, RateLimit, handler_factory, upstream

REDIRECT = 'http://127.0.0.1:17891/oauth/callback'
PAYLOAD = {'grant_type': 'authorization_code', 'code': 'code', 'code_verifier': 'a' * 43, 'redirect_uri': REDIRECT}


class BrokerTests(unittest.TestCase):
    def test_code_form(self):
        form = urllib.parse.parse_qs(make_form(PAYLOAD, 'client', 'secret', REDIRECT).decode())
        self.assertEqual(form['client_secret'], ['secret'])
        self.assertEqual(form['redirect_uri'], [REDIRECT])

    def test_refresh_form(self):
        form = urllib.parse.parse_qs(make_form({'grant_type':'refresh_token','refresh_token':'fake'}, 'client', 'secret', REDIRECT).decode())
        self.assertEqual(form['refresh_token'], ['fake'])

    def test_rejects_bad_requests(self):
        for p in ([], {'grant_type':'client_credentials'}, dict(PAYLOAD, redirect_uri='https://evil.invalid'), dict(PAYLOAD, code_verifier='a'), dict(PAYLOAD, client_secret='override'), {'grant_type':'refresh_token', 'refresh_token': []}):
            with self.subTest(p=p), self.assertRaises(InvalidRequest):
                make_form(p, 'client', 'secret', REDIRECT)

    def test_response_strips_extra_fields(self):
        value = clean_token_response({'access_token':'a'*20, 'refresh_token':'r', 'expires_in':3600, 'client_secret':'hidden'})
        self.assertEqual(set(value), {'access_token','refresh_token','expires_in'})
        with self.assertRaises(ValueError):
            clean_token_response({'access_token':'a'*20, 'refresh_token':'r', 'expires_in':True})

    def test_limit(self):
        limit = RateLimit(2, 60)
        self.assertTrue(limit.allow())
        self.assertTrue(limit.allow())
        self.assertFalse(limit.allow())

    def test_http_exchange(self):
        forms = []
        def mock(form):
            forms.append(form)
            return 200, {'access_token':'a'*20,'refresh_token':'r','expires_in':3600}
        server = ThreadingHTTPServer(('127.0.0.1', 0), handler_factory('client', 'secret', REDIRECT, mock))
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            url = f'http://127.0.0.1:{server.server_port}/v1/token'
            def post(payload, extra=None):
                return urllib.request.urlopen(urllib.request.Request(url, data=json.dumps(payload).encode(), headers={'Content-Type':'application/json', **(extra or {})}), timeout=3)
            with post(PAYLOAD) as result:
                self.assertEqual(result.status, 200)
                self.assertEqual(result.headers['Cache-Control'], 'no-store')
                self.assertEqual(json.load(result)['refresh_token'], 'r')
            for payload, extra in [(dict(PAYLOAD,redirect_uri='https://evil.invalid'),{}), (PAYLOAD,{'Origin':'https://evil.invalid'})]:
                with self.assertRaises(urllib.error.HTTPError) as err:
                    post(payload, extra)
                self.assertEqual(err.exception.code, 400)
                err.exception.close()
            self.assertEqual(len(forms), 1)
        finally:
            server.shutdown()
            server.server_close()
            worker.join()

    def test_upstream_catches_http_exception(self):
        class BrokenOpener:
            def open(self, request, timeout=20):
                raise http.client.BadStatusLine("corrupt")

        status, body = upstream(b"grant_type=refresh_token&refresh_token=r", opener=BrokenOpener())
        self.assertEqual(status, 502)
        self.assertEqual(body, {"error": "upstream_unavailable"})


if __name__ == '__main__':
    unittest.main()
