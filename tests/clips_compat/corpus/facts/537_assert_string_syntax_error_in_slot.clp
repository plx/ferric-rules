; A syntax error in a slot ends the actions.
(deftemplate t (slot a))
(defrule r
  =>
  (printout t before crlf)
  (printout t (assert-string "(t (a =))") crlf)
  (printout t after crlf))
