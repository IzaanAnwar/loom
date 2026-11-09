# Hostile body

**still rendered**

<script>alert(1)</script>
<SCRIPT SRC=//evil.example/x.js></SCRIPT>
<img src=x onerror=alert(1)>
<img src="javascript:alert(1)">
<a href="javascript:alert(1)">raw link</a>
<a href="JaVaScRiPt:alert(1)">mixed case</a>
<a href="&#106;avascript:alert(1)">entity</a>
<a href="vbscript:msgbox(1)">vb</a>
<a href="data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==">data</a>
<a href="https://example.com/ok" onclick="alert(1)">fine link</a>
<iframe src="https://evil.example"></iframe>
<iframe srcdoc="<script>alert(1)</script>"></iframe>
<object data="x.swf"></object>
<embed src="x.swf">
<svg onload=alert(1)><circle r=1></circle></svg>
<style>body{display:none}</style>
<form action="https://evil.example"><input name=x></form>
<meta http-equiv="refresh" content="0;url=https://evil.example">
<base href="https://evil.example/">
<div onmouseover="alert(1)">hover</div>

[md link](javascript:alert(1))
[md entity link](javascript&#58;alert(1))
![md image](javascript:alert(1))
<javascript:alert(1)>
