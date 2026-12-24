; A local variable ends the actions.
(deftemplate t (slot a))
(defrule r
  =>
  (printout t before crlf)
  (printout t (assert-string "(b ?x)") crlf)
  (printout t after crlf))
