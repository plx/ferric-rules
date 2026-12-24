; A body may be empty or an atom after `do`, and may go on with atoms after a call.
(deffunction last (?n)
  (loop-for-count (?i 1 ?n) do ?i))

(defrule loops
  =>
  (bind ?n 0)
  (while (< ?n 2) (bind ?n (+ ?n 1)) x)
  (printout t ?n " " (while FALSE do 1) " " (loop-for-count 2 do) crlf)
  (loop-for-count (?i 1 2) (printout t ?i " ") ?i)
  (printout t (last 3) " " (progn$ (?v (create$ a b)) ?v) " "
    (foreach ?v (create$ c d) ?v) crlf))
