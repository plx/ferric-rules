; A case or default without actions returns FALSE.
(deffunction f (?x)
  (switch ?x
    (case 1 then)
    (case 2 then 22)
    (case (switch 1 (case 1 then)) then (switch 2 (case 2 then) (default inner)))
    (default)))
(deffunction g (?x) (switch ?x (case 1 then) (default 9)))
(defrule from-actions
  (test (not (switch 1 (case 1 then) (default 5))))
  =>
  (switch 1 (case 1 then) (default (printout t never crlf)))
  (printout t (f 1) " " (f 2) " " (f FALSE) " " (f 3) crlf)
  (printout t (g 1) " " (g 2) crlf)
  (printout t (eval "(switch 1 (case 1 then) (default 5))") " " (switch 1) crlf))
