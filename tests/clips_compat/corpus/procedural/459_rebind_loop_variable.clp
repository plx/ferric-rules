; A rule cannot rebind a loop variable, even from a loop nested inside it.
(defrule r =>
  (loop-for-count (?i 1 2) do
    (loop-for-count (?j 1 2) do
      (if (> ?j 1) then (bind ?i 3)))
    (printout t "unexpected " ?i crlf)))
