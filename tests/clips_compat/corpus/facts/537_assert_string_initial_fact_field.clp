; A field of initial-fact ends the actions.
(deftemplate t (slot a))
(defrule r
  =>
  (printout t before crlf)
  (printout t (assert-string "(initial-fact 1)") crlf)
  (printout t after crlf))
