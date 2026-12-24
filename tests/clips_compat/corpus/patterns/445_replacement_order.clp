; Conditions look for a replacement match in turn, the one that was decided last
; first, and stop at the first match.
(deffunction say (?tag ?x) (printout t ?tag " " ?x crlf) TRUE)
(defrule none (key ?k) (not (item ?x&:(say none ?x)&:(> ?x ?k))) => (printout t "none" crlf))
(defrule some (key ?k) (exists (item ?x) (test (say some (- ?x ?k)))) => (printout t "some" crlf))
(defrule none-after (key ?k) (not (item ?x&:(> ?x ?k)&:(say after ?x))) =>
  (printout t "none after" crlf))
(defrule every (key ?k) (item ?x&:(> ?x ?k)&:(say every ?x)) => (printout t "every" crlf))
