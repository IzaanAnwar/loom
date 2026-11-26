{{- define "loom-hub.name" -}}
{{- .Chart.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "loom-hub.fullname" -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "loom-hub.labels" -}}
app.kubernetes.io/name: {{ include "loom-hub.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end -}}

{{- define "loom-hub.selector" -}}
app.kubernetes.io/name: {{ include "loom-hub.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}
