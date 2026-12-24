; Only deftemplate, defglobal, deffunction, defgeneric and defclass can be
; exported.
(defmodule B (export BAD ?ALL))
