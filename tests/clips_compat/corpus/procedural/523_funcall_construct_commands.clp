; These commands report a wrong argument count and go on.
(defrule r =>
  (printout t "undefrule" crlf)
  (funcall undefrule)
  (funcall undeffacts a b)
  (printout t "[" (funcall ppdefrule) "]" crlf))
