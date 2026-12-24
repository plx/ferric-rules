; A do is the first action of the loop, and its value if there is no other.
(defrule r
  =>
  (printout t (foreach ?i (create$ 1 2) do) crlf)
  (printout t (foreach ?i (create$ 1 2) do ?i) crlf)
  (printout t (progn$ (?i (create$ 1 2)) do) crlf)
  (foreach ?i (create$ a b) do (printout t ?i-index ?i crlf)))
