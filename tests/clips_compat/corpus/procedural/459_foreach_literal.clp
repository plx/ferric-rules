; `foreach` rejects a literal as `progn$` does.
(deffunction f () (foreach ?v abc do (printout t "body " ?v crlf)))
