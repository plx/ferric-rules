; What the actions have left to evaluate stops too: arguments, loops, queries and
; the bodies of functions.
(defglobal ?*made* = none ?*list* = none)
(deffunction value () (printout t "value" crlf) 1)
(deffunction body () (assert (item c)) (printout t "after in body" crlf) 7)
(defrule bad (item $? ?x&:(> ?x 0)) => (printout t "bad" crlf))
(defrule printed (go 1) => (printout t "a " (assert (item 1 b)) " b" crlf) (printout t "never" crlf))
(defrule bound (go 2) => (bind ?*made* (assert (item d))) (printout t "never" crlf))
(defrule branch (go 3) => (printout t (fact-existp ?*made*) crlf)
  (if (assert (item e)) then (printout t "then" crlf) else (printout t "else" crlf)))
(defrule sequence (go 4) => (bind ?*list* (create$ (assert (item f)) (value) 3)))
(defrule loop (go 5) => (printout t ?*list* crlf)
  (loop-for-count (?i 1 3) do (printout t "loop " ?i crlf) (assert (item (sym-cat z ?i)))))
(defrule callee (go 6) => (printout t "body" crlf) (body) (printout t "never" crlf))
(defrule query (go 7) =>
  (do-for-all-facts ((?i go)) TRUE (printout t "query" crlf) (assert (item g))))
(defrule while (go 8) => (while TRUE do (printout t "while" crlf) (assert (item h))))
(defrule end (go 9) => (printout t "end" crlf))
