; A syntax error ends the actions.
(deftemplate t (slot a))
(defrule r
  =>
  (printout t before crlf)
  (printout t (assert-string "(b (if TRUE))") crlf)
  (printout t after crlf))
