(defrule r
  =>
  (printout t (close nosuch) " " (close "nosuch") " " (close [nosuch]) crlf)
  (printout t (close 1) " " (close 1.5) " " (close stdin) " " (close) crlf))
